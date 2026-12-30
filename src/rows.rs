//! Files of any size as numbered rows: CSV tables, and text that is too large for the editor.
//!
//! Only the position of every 64th row is kept, so 10 million rows cost about 1 MB. The rows on
//! screen are read from the disk when they are needed.

use crate::files;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// Rows between two marks.
const STRIDE: u64 = 64;
const CHUNK: usize = 1 << 20;
/// A quoted field longer than this has a quote that nobody closed.
const MAX_FIELD: u64 = 1 << 20;
/// Only so much of a very long row is shown.
const MAX_ROW: usize = 4 << 20;
const CACHED_BLOCKS: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// One line is one row with one cell.
    Lines,
    Csv {
        delimiter: u8,
    },
}

/// `STRIDE` parsed rows.
struct Block {
    text: String,
    /// End of each cell in `text`; a cell starts where the previous one ends.
    ends: Vec<u32>,
    /// Index in `ends` after the last cell of each row.
    rows: Vec<u32>,
}

impl Block {
    fn cell(&self, row: usize, column: usize) -> Option<&str> {
        let first = if row == 0 {
            0
        } else {
            *self.rows.get(row - 1)? as usize
        };
        let at = first + column;

        if at >= *self.rows.get(row)? as usize {
            return None;
        }

        let start = if at == 0 { 0 } else { self.ends[at - 1] as usize };

        self.text.get(start..self.ends[at] as usize)
    }

    fn columns(&self, row: usize) -> usize {
        let first = if row == 0 { 0 } else { self.rows[row - 1] };
        (self.rows[row] - first) as usize
    }
}

#[derive(Default)]
struct Cache {
    blocks: Vec<(u64, Arc<Block>)>,
}

pub struct RowFile {
    path: PathBuf,
    file: Mutex<File>,
    size: u64,
    pub format: Format,
    /// False for a file that is not UTF-8: its bytes are read as Windows-1252.
    utf8: bool,
    marks: RwLock<Vec<u64>>,
    rows: AtomicU64,
    columns: AtomicU64,
    scanned: AtomicU64,
    done: AtomicBool,
    cancel: AtomicBool,
    cache: Mutex<Cache>,
    /// Rows changed by the user and not saved yet.
    edits: RwLock<HashMap<u64, Vec<String>>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellPos {
    pub row: u64,
    pub column: usize,
}

/// Picks the delimiter that splits the first lines most evenly.
pub fn detect_delimiter(sample: &[u8]) -> u8 {
    let lines: Vec<&[u8]> = sample
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .take(20)
        .collect();

    [b',', b';', b'\t', b'|']
        .into_iter()
        .max_by_key(|&d| {
            let counts: Vec<usize> = lines.iter().map(|l| split_row(l, d).len() - 1).collect();
            let first = counts.first().copied().unwrap_or(0);
            let same = counts.iter().filter(|c| **c == first && first > 0).count();

            (same, first, d == b',')
        })
        .unwrap_or(b',')
}

/// Splits a row into cells. A quote counts only at the start of a cell.
fn split_row(row: &[u8], delimiter: u8) -> Vec<Vec<u8>> {
    let mut cells = Vec::new();
    let mut at = 0;

    loop {
        let mut cell = Vec::new();

        if row.get(at) == Some(&b'"') {
            at += 1;

            while let Some(&b) = row.get(at) {
                at += 1;

                if b == b'"' {
                    if row.get(at) != Some(&b'"') {
                        break;
                    }

                    at += 1;
                }

                cell.push(b);
            }
        }

        let end = memchr::memchr(delimiter, &row[at..]).map_or(row.len(), |i| at + i);
        cell.extend_from_slice(&row[at..end]);
        cells.push(cell);

        if end == row.len() {
            return cells;
        }

        at = end + 1;
    }
}

/// Finds the row ends in a stream of chunks. It holds what must survive from one chunk to the next.
struct Splitter {
    delimiter: Option<u8>,
    in_quotes: bool,
    /// Where the open quote is.
    opened: u64,
    previous: u8,
    /// The previous byte closed a quote, so a quote now is an escaped one.
    closed: bool,
}

impl Splitter {
    fn new(format: Format) -> Self {
        let delimiter = match format {
            Format::Lines => None,
            Format::Csv { delimiter } => Some(delimiter),
        };

        Self {
            delimiter,
            in_quotes: false,
            opened: 0,
            previous: b'\n',
            closed: false,
        }
    }

    /// Calls `row_end` with the offset after each row. Returns the offset to continue from when a
    /// quote turned out to be a plain character.
    fn feed(&mut self, chunk: &[u8], base: u64, mut row_end: impl FnMut(u64)) -> Option<u64> {
        let Some(delimiter) = self.delimiter else {
            memchr::memchr_iter(b'\n', chunk).for_each(|i| row_end(base + i as u64 + 1));
            return None;
        };

        let mut at = 0;

        while at < chunk.len() {
            if self.in_quotes {
                let Some(i) = memchr::memchr(b'"', &chunk[at..]) else {
                    break;
                };

                at += i + 1;
                self.in_quotes = false;
                self.closed = true;
                self.previous = b'"';
                continue;
            }

            if self.closed && chunk[at] == b'"' {
                self.in_quotes = true;
                self.closed = false;
                at += 1;
                continue;
            }

            self.closed = false;

            let Some(i) = memchr::memchr2(b'\n', b'"', &chunk[at..]) else {
                break;
            };

            let hit = at + i;
            let previous = if hit == 0 { self.previous } else { chunk[hit - 1] };

            if chunk[hit] == b'\n' {
                row_end(base + hit as u64 + 1);
            } else if previous == delimiter || previous == b'\n' {
                self.in_quotes = true;
                self.opened = base + hit as u64;
            }

            at = hit + 1;
        }

        if let Some(&last) = chunk.last() {
            self.previous = last;
        }

        if self.in_quotes && base + chunk.len() as u64 - self.opened > MAX_FIELD {
            self.in_quotes = false;
            self.closed = false;
            self.previous = b'"';

            return Some(self.opened + 1);
        }

        None
    }
}

impl RowFile {
    /// Opens the file. `format` None means CSV with a detected delimiter. Call `scan` afterwards.
    pub fn open(path: &Path, format: Option<Format>) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        let mut sample = Vec::new();
        (&mut file).take(CHUNK as u64).read_to_end(&mut sample)?;
        let bom = if sample.starts_with(b"\xEF\xBB\xBF") { 3 } else { 0 };
        let utf8 = match std::str::from_utf8(&sample) {
            Ok(_) => true,
            // Cut in the middle of a character.
            Err(error) => error.error_len().is_none(),
        };
        let format = format.unwrap_or_else(|| Format::Csv {
            delimiter: detect_delimiter(&sample[bom..sample.len().min(65536)]),
        });

        Ok(Self {
            path: path.to_owned(),
            file: Mutex::new(file),
            size,
            format,
            utf8,
            marks: RwLock::new(vec![bom as u64]),
            rows: AtomicU64::new(0),
            columns: AtomicU64::new(1),
            scanned: AtomicU64::new(0),
            done: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            cache: Mutex::default(),
            edits: RwLock::default(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Finds all rows. Runs on its own thread; `progress` is called now and then.
    pub fn scan(&self, mut progress: impl FnMut()) -> io::Result<()> {
        // Its own handle, so that the screen never waits for the scan.
        let mut file = File::open(&self.path)?;
        let mut chunk = vec![0; CHUNK];
        let mut splitter = Splitter::new(self.format);
        let start = self.marks.read().unwrap()[0];
        let mut offset = file.seek(SeekFrom::Start(start))?;
        let mut rows = 0;
        let mut row_start = offset;
        let mut marks = Vec::new();

        while !self.cancel.load(Ordering::Relaxed) {
            let read = file.read(&mut chunk)?;

            if read == 0 {
                break;
            }

            let again = splitter.feed(&chunk[..read], offset, |end| {
                rows += 1;
                row_start = end;

                if rows % STRIDE == 0 {
                    marks.push(end);
                }
            });
            offset = match again {
                Some(at) => file.seek(SeekFrom::Start(at))?,
                None => offset + read as u64,
            };

            self.marks.write().unwrap().append(&mut marks);
            let first = self.rows.swap(rows, Ordering::Release) == 0;
            self.scanned.store(offset, Ordering::Relaxed);

            if first || offset % (64 * CHUNK as u64) < CHUNK as u64 {
                progress();
            }
        }

        // The last row may have no line ending.
        if row_start < self.size {
            self.rows.store(rows + 1, Ordering::Release);
        }

        self.done.store(true, Ordering::Release);
        progress();

        Ok(())
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_done(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }

    /// Scanned part, from 0 to 1.
    pub fn progress(&self) -> f32 {
        if self.is_done() {
            1.0
        } else {
            self.scanned.load(Ordering::Relaxed) as f32 / self.size.max(1) as f32
        }
    }

    pub fn rows(&self) -> u64 {
        self.rows.load(Ordering::Acquire)
    }

    /// The most columns seen so far.
    pub fn columns(&self) -> usize {
        self.columns.load(Ordering::Relaxed) as usize
    }

    fn decode(&self, bytes: &[u8], out: &mut String) {
        if self.utf8 {
            for chunk in bytes.utf8_chunks() {
                out.push_str(chunk.valid());

                if !chunk.invalid().is_empty() {
                    out.push('\u{FFFD}');
                }
            }
        } else {
            out.push_str(&encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes).0);
        }
    }

    /// The raw bytes of the rows `index * STRIDE ..`, and how many rows that are.
    fn read_block(&self, index: u64) -> Option<(Vec<u8>, usize)> {
        let rows = self.rows();
        let first = index * STRIDE;

        if first >= rows {
            return None;
        }

        let marks = self.marks.read().unwrap();
        let start = *marks.get(index as usize)?;
        let scanned = if self.is_done() {
            self.size
        } else {
            self.scanned.load(Ordering::Relaxed)
        };
        let end = marks.get(index as usize + 1).copied().unwrap_or(scanned);
        drop(marks);
        let mut bytes = Vec::new();
        let mut file = self.file.lock().unwrap();
        file.seek(SeekFrom::Start(start)).ok()?;
        (&mut *file)
            .take(end.saturating_sub(start))
            .read_to_end(&mut bytes)
            .ok()?;

        Some((bytes, (rows - first).min(STRIDE) as usize))
    }

    fn row_ranges(&self, bytes: &[u8], count: usize) -> Vec<std::ops::Range<usize>> {
        let mut splitter = Splitter::new(self.format);
        let mut ends = Vec::with_capacity(count);
        let mut from = 0;

        while let Some(at) = splitter.feed(&bytes[from..], from as u64, |end| ends.push(end as usize)) {
            from = at as usize;
        }

        ends.push(bytes.len());
        ends.truncate(count);
        let mut start = 0;

        ends.into_iter()
            .map(|end| {
                let range = start..end;
                start = end;
                let mut stop = range.end;

                if stop > range.start && bytes[stop - 1] == b'\n' {
                    stop -= 1;

                    if stop > range.start && bytes[stop - 1] == b'\r' {
                        stop -= 1;
                    }
                }

                range.start..stop.min(range.start + MAX_ROW)
            })
            .collect()
    }

    fn parse(&self, bytes: &[u8], count: usize) -> Block {
        let mut block = Block {
            text: String::with_capacity(bytes.len()),
            ends: Vec::new(),
            rows: Vec::new(),
        };

        for range in self.row_ranges(bytes, count) {
            match self.format {
                Format::Lines => {
                    self.decode(&bytes[range], &mut block.text);
                    block.ends.push(block.text.len() as u32);
                }
                Format::Csv { delimiter } => {
                    for cell in split_row(&bytes[range], delimiter) {
                        self.decode(&cell, &mut block.text);
                        block.ends.push(block.text.len() as u32);
                    }
                }
            }

            block.rows.push(block.ends.len() as u32);
        }

        let widest = (0..block.rows.len()).map(|r| block.columns(r)).max().unwrap_or(0);
        self.columns.fetch_max(widest as u64, Ordering::Relaxed);

        block
    }

    fn block(&self, index: u64) -> Option<Arc<Block>> {
        let mut cache = self.cache.lock().unwrap();

        if let Some(at) = cache.blocks.iter().position(|(i, _)| *i == index) {
            let entry = cache.blocks.remove(at);
            let block = entry.1.clone();
            cache.blocks.push(entry);

            return Some(block);
        }

        let (bytes, count) = self.read_block(index)?;
        let block = Arc::new(self.parse(&bytes, count));

        // While the scan runs, the last block may still grow.
        if count == STRIDE as usize || self.is_done() {
            if cache.blocks.len() >= CACHED_BLOCKS {
                cache.blocks.remove(0);
            }

            cache.blocks.push((index, block.clone()));
        }

        Some(block)
    }

    /// Calls `f` with each cell of a row, left to right.
    pub fn for_each_cell(&self, row: u64, mut f: impl FnMut(usize, &str)) {
        if let Some(cells) = self.edits.read().unwrap().get(&row) {
            cells.iter().enumerate().for_each(|(i, cell)| f(i, cell));
            return;
        }

        self.for_each_stored_cell(row, f);
    }

    /// Like `for_each_cell`, but without the changes that are not saved yet.
    fn for_each_stored_cell(&self, row: u64, mut f: impl FnMut(usize, &str)) {
        let Some(block) = self.block(row / STRIDE) else {
            return;
        };

        let row = (row % STRIDE) as usize;

        if row < block.rows.len() {
            for column in 0..block.columns(row) {
                f(column, block.cell(row, column).unwrap_or(""));
            }
        }
    }

    pub fn cell(&self, row: u64, column: usize) -> String {
        if let Some(cells) = self.edits.read().unwrap().get(&row) {
            return cells.get(column).cloned().unwrap_or_default();
        }

        self.block(row / STRIDE)
            .and_then(|b| b.cell((row % STRIDE) as usize, column).map(str::to_owned))
            .unwrap_or_default()
    }

    pub fn is_edited(&self) -> bool {
        !self.edits.read().unwrap().is_empty()
    }

    pub fn is_row_edited(&self, row: u64) -> bool {
        self.edits.read().unwrap().contains_key(&row)
    }

    /// Changes a cell. Returns the row as it was, for `restore_row`.
    pub fn set_cell(&self, row: u64, column: usize, text: String) -> Option<Vec<String>> {
        let old = self.edits.read().unwrap().get(&row).cloned();
        let mut cells = Vec::new();
        self.for_each_cell(row, |_, cell| cells.push(cell.to_owned()));

        if cells.len() <= column {
            cells.resize(column + 1, String::new());
        }

        cells[column] = text;
        self.edits.write().unwrap().insert(row, cells);

        old
    }

    /// Puts back what `set_cell` returned, and returns what it replaced.
    pub fn restore_row(&self, row: u64, old: Option<Vec<String>>) -> Option<Vec<String>> {
        let mut edits = self.edits.write().unwrap();

        match old {
            Some(cells) => edits.insert(row, cells),
            None => edits.remove(&row),
        }
    }

    pub fn stored_row(&self, row: u64) -> Vec<String> {
        let mut cells = Vec::new();
        self.for_each_stored_cell(row, |_, cell| cells.push(cell.to_owned()));

        cells
    }

    fn encode_row(&self, cells: &[String], delimiter: u8) -> io::Result<Vec<u8>> {
        let mut text = String::new();

        for (i, cell) in cells.iter().enumerate() {
            if i > 0 {
                text.push(delimiter as char);
            }

            if cell.contains([delimiter as char, '"', '\n', '\r']) {
                text.push('"');
                text.push_str(&cell.replace('"', "\"\""));
                text.push('"');
            } else {
                text.push_str(cell);
            }
        }

        if self.utf8 {
            return Ok(text.into_bytes());
        }

        let (bytes, _, unmappable) = encoding_rs::WINDOWS_1252.encode(&text);

        if unmappable {
            return Err(io::Error::other(
                "This file uses the old Windows-1252 encoding, which has no code for a character that you typed.",
            ));
        }

        Ok(bytes.into_owned())
    }

    /// Writes the file with the edited rows. All other bytes stay as they are. The scan must be done.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let Format::Csv { delimiter } = self.format else {
            return Err(io::Error::other("This file is read-only."));
        };

        if !self.is_done() {
            return Err(io::Error::other(
                "The file is still loading. Try again when it is done.",
            ));
        }

        let edits = self.edits.read().unwrap().clone();
        let mut rows: Vec<u64> = edits.keys().copied().collect();
        rows.sort_unstable();
        let mut source = File::open(&self.path)?;

        if source.metadata()?.len() != self.size {
            return Err(io::Error::other(
                "Another program changed this file. Open it again before you edit it.",
            ));
        }

        files::write_with(path, |file| {
            let mut out = BufWriter::with_capacity(CHUNK, file);
            let mut copied = 0;

            for group in rows.chunk_by(|a, b| a / STRIDE == b / STRIDE) {
                let index = group[0] / STRIDE;
                let (bytes, count) = self
                    .read_block(index)
                    .ok_or_else(|| io::Error::other("A row is missing."))?;
                let base = self.marks.read().unwrap()[index as usize];
                let ranges = self.row_ranges(&bytes, count);

                for row in group {
                    let range = ranges[(row % STRIDE) as usize].clone();
                    source.seek(SeekFrom::Start(copied))?;
                    io::copy(
                        &mut (&mut source).take(base + range.start as u64 - copied),
                        &mut out,
                    )?;
                    out.write_all(&self.encode_row(&edits[row], delimiter)?)?;
                    copied = base + range.end as u64;
                }
            }

            source.seek(SeekFrom::Start(copied))?;
            io::copy(&mut source, &mut out)?;
            out.flush()
        })
    }

    /// Finds the next cell that matches, after (or before) `from`; wraps around once.
    pub fn find(
        &self,
        pattern: &regex::Regex,
        from: CellPos,
        forward: bool,
        cancel: &AtomicBool,
    ) -> Option<CellPos> {
        let rows = self.rows();

        if rows == 0 {
            return None;
        }

        let blocks = rows.div_ceil(STRIDE);
        let start = (from.row / STRIDE).min(blocks - 1);

        for step in 0..=blocks {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }

            let index = if forward {
                (start + step) % blocks
            } else {
                (start + 2 * blocks - step) % blocks
            };
            let (bytes, count) = self.read_block(index)?;
            let block = self.parse(&bytes, count);
            let mut hits = Vec::new();

            for row in 0..count.min(block.rows.len()) {
                let number = index * STRIDE + row as u64;
                let edits = self.edits.read().unwrap();

                if let Some(cells) = edits.get(&number) {
                    hits.extend(
                        (0..cells.len())
                            .filter(|c| pattern.is_match(&cells[*c]))
                            .map(|column| CellPos { row: number, column }),
                    );
                    continue;
                }

                hits.extend(
                    (0..block.columns(row))
                        .filter(|c| pattern.is_match(block.cell(row, *c).unwrap_or("")))
                        .map(|column| CellPos { row: number, column }),
                );
            }

            let after = |p: &CellPos| (p.row, p.column) > (from.row, from.column);
            let before = |p: &CellPos| (p.row, p.column) < (from.row, from.column);
            let hit = match (forward, step == 0) {
                (true, true) => hits.into_iter().find(after),
                (true, false) => hits.into_iter().next(),
                (false, true) => hits.into_iter().rfind(before),
                (false, false) => hits.into_iter().next_back(),
            };

            if hit.is_some() {
                return hit;
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(name: &str, content: &[u8]) -> RowFile {
        let path = std::env::temp_dir().join(format!("kilat-rows-{name}-{}", std::process::id()));
        std::fs::write(&path, content).unwrap();
        let file = RowFile::open(&path, None).unwrap();
        file.scan(|| ()).unwrap();

        file
    }

    fn row(file: &RowFile, row: u64) -> Vec<String> {
        let mut cells = Vec::new();
        file.for_each_cell(row, |_, cell| cells.push(cell.to_owned()));

        cells
    }

    #[test]
    fn quotes_hide_delimiters_and_line_ends() {
        let file = open(
            "quotes",
            b"\xEF\xBB\xBFa,b\r\n\"x, \"\"y\"\"\nz\",2\r\n5\" pipe,3\n,",
        );
        assert_eq!(file.rows(), 4);
        assert_eq!(row(&file, 0), ["a", "b"]);
        assert_eq!(row(&file, 1), ["x, \"y\"\nz", "2"]);
        assert_eq!(row(&file, 2), ["5\" pipe", "3"]);
        assert_eq!(row(&file, 3), ["", ""]);
        assert_eq!(file.columns(), 2);
    }

    #[test]
    fn the_delimiter_is_detected() {
        assert_eq!(detect_delimiter(b"a;b;c\n1,5;2;3\n"), b';');
        assert_eq!(detect_delimiter(b"a\tb\n1\t2\n"), b'\t');
        assert_eq!(detect_delimiter(b"name\nx\n"), b',');
    }

    #[test]
    fn rows_are_found_across_blocks_and_chunks() {
        let mut text = String::new();

        for i in 0..200_000 {
            text.push_str(&format!("{i},\"line\n{i}\",end\n"));
        }

        let file = open("large", text.as_bytes());
        assert_eq!(file.rows(), 200_000);

        for i in [0, 63, 64, 99_999, 199_999] {
            assert_eq!(row(&file, i), [i.to_string(), format!("line\n{i}"), "end".into()]);
        }
    }

    #[test]
    fn a_quote_that_never_closes_does_not_swallow_the_file() {
        let mut text = String::from("a,\"open\n");

        for i in 0..400_000 {
            text.push_str(&format!("{i},x\n"));
        }

        let file = open("unclosed", text.as_bytes());
        assert_eq!(file.rows(), 400_001);
        assert_eq!(row(&file, 400_000), ["399999", "x"]);
    }

    #[test]
    fn a_save_changes_only_the_edited_rows() {
        let mut text = String::from("id;name\r\n");

        for i in 0..300 {
            text.push_str(&format!("{i};\"n{i}\"\r\n"));
        }

        let file = open("save", text.as_bytes());
        assert_eq!(file.set_cell(1, 1, "a;b".into()), None);
        file.set_cell(300, 1, "last \"one\"".into());
        assert_eq!(file.cell(1, 1), "a;b");
        let target = file.path().with_extension("out");
        file.save(&target).unwrap();
        let expected =
            text.replace("0;\"n0\"", "0;\"a;b\"")
                .replacen("299;\"n299\"", "299;\"last \"\"one\"\"\"", 1);
        // Row 1 is "0", and "10;", "20;" also end in `0;`, but their names differ.
        assert_eq!(std::fs::read_to_string(&target).unwrap(), expected);

        let old = file.restore_row(1, None);
        assert_eq!(old, Some(vec!["0".to_owned(), "a;b".to_owned()]));
        assert_eq!(file.cell(1, 1), "n0");
    }

    #[test]
    fn find_goes_both_ways_and_wraps() {
        let text: String = (0..500).map(|i| format!("{i},v{}\n", i % 100)).collect();
        let file = open("find", text.as_bytes());
        let cancel = AtomicBool::new(false);
        let pattern = regex::Regex::new("^v42$").unwrap();
        let find = |row, forward| {
            file.find(&pattern, CellPos { row, column: 1 }, forward, &cancel)
                .unwrap()
                .row
        };
        assert_eq!(find(0, true), 42);
        assert_eq!(find(42, true), 142);
        assert_eq!(find(442, true), 42);
        assert_eq!(find(142, false), 42);
        assert_eq!(find(42, false), 442);
    }

    #[test]
    fn old_encodings_and_plain_lines_work() {
        let file = open("ansi", b"caf\xE9,1\n");
        assert_eq!(row(&file, 0), ["café", "1"]);
        let lines = RowFile::open(file.path(), Some(Format::Lines)).unwrap();
        lines.scan(|| ()).unwrap();
        assert_eq!(row(&lines, 0), ["café,1"]);
    }
}
