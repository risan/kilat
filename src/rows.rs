//! Files of any size as numbered rows: CSV tables, and text that is too large for the editor.
//!
//! Only the positions of some rows are kept, at most 1 MB in total for a file of any size. The rows
//! on screen are read from the disk when they are needed. A save copies every byte that the user did
//! not change.

use crate::buffer::Spot;
use crate::files::{self, Expect, Stamp};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

const CHUNK: usize = 1 << 20;
/// A quote that is not closed within this distance is a plain character.
const MAX_FIELD: u64 = 1 << 20;
/// Only so much of a very long row is shown. Such a row cannot be edited.
const MAX_ROW: u64 = 4 << 20;
/// The distance between two marks at first; it doubles when there are too many marks.
const GAP: Gap = Gap {
    rows: 64,
    bytes: 256 << 10,
};
const MAX_MARKS: usize = 65_536;
/// Limits for the blocks that are kept, by their memory and by their number.
const MAX_CACHE: usize = 16 << 20;
const MAX_BLOCKS: usize = 256;
const TOO_LONG: &str = "This row is longer than 4 MB, so it is only shown in part.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// One line is one row with one cell.
    Lines,
    Csv {
        delimiter: u8,
    },
}

/// The place of a row in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mark {
    offset: u64,
    row: u64,
}

#[derive(Clone, Copy)]
struct Gap {
    rows: u64,
    bytes: u64,
}

impl Gap {
    fn is_reached(&self, from: Mark, to: Mark) -> bool {
        to.row - from.row >= self.rows || to.offset - from.offset >= self.bytes
    }
}

/// What the scan knows so far. All of it changes together.
struct Index {
    marks: Vec<Mark>,
    gap: Gap,
    /// The end of the last complete row.
    end: Mark,
    state: State,
}

#[derive(Clone, PartialEq, Eq)]
enum State {
    Scanning,
    Done,
    Failed(String),
}

impl Index {
    /// Takes over the row ends of a chunk. Drops marks when there are too many.
    fn add(&mut self, marks: &mut Vec<Mark>, end: Mark) {
        self.marks.append(marks);
        self.end = end;

        while self.marks.len() > MAX_MARKS {
            self.gap.rows *= 2;
            self.gap.bytes *= 2;
            let gap = self.gap;
            let mut last = self.marks[0];
            self.marks.retain(|&mark| {
                let keep = mark == last || gap.is_reached(last, mark);

                if keep {
                    last = mark;
                }

                keep
            });
        }
    }

    /// The index after a save that changed the size of rows. `growth` holds the total up to each
    /// changed row.
    fn moved(&self, growth: &[(u64, i64)]) -> Self {
        let grown = |mark: &Mark| {
            let after = growth.partition_point(|g| g.0 < mark.row);
            after.checked_sub(1).map_or(0, |i| growth[i].1)
        };
        let shift = |mark: &Mark| Mark {
            offset: mark.offset.saturating_add_signed(grown(mark)),
            row: mark.row,
        };
        let most = self
            .marks
            .iter()
            .zip(self.marks.iter().skip(1).chain([&self.end]))
            .map(|(from, to)| grown(to) - grown(from))
            .max();

        Self {
            marks: self.marks.iter().map(shift).collect(),
            gap: Gap {
                rows: self.gap.rows,
                bytes: self.gap.bytes + most.unwrap_or(0).max(0) as u64,
            },
            end: shift(&self.end),
            state: self.state.clone(),
        }
    }
}

/// The raw bytes of some rows that follow each other.
struct Raw {
    first: u64,
    /// Where `bytes` starts in the file.
    offset: u64,
    bytes: Vec<u8>,
    /// The rows without their line ends.
    rows: Vec<Range<usize>>,
    /// The last row is longer than what was read.
    cut: bool,
}

/// The same rows as text.
struct Block {
    first: u64,
    utf8: bool,
    /// Rows that are not here completely, counted from `first`.
    cut: Vec<usize>,
    text: String,
    /// End of each cell in `text`; a cell starts where the previous one ends.
    ends: Vec<u32>,
    /// Index in `ends` after the last cell of each row.
    rows: Vec<u32>,
}

impl Block {
    fn cells(&self, row: usize) -> Range<usize> {
        let first = if row == 0 { 0 } else { self.rows[row - 1] };

        first as usize..self.rows[row] as usize
    }

    fn text(&self, cell: usize) -> &str {
        let start = if cell == 0 { 0 } else { self.ends[cell - 1] };

        &self.text[start as usize..self.ends[cell] as usize]
    }

    fn end(&self) -> u64 {
        self.first + self.rows.len() as u64
    }

    fn memory(&self) -> usize {
        self.text.capacity() + 4 * (self.ends.capacity() + self.rows.capacity())
    }
}

pub struct RowFile {
    path: PathBuf,
    /// Read at given positions, so that all threads can use it. When another program replaces the
    /// file, this still reads the old one.
    file: File,
    stamp: Option<Stamp>,
    size: u64,
    pub format: Format,
    /// A quoted field is so long that its quote was taken for a plain character. Other programs may
    /// see other rows, so a change could break them.
    uncertain: AtomicBool,
    /// The row with a quote that never closes. There is at most one such quote.
    open_quote: OnceLock<u64>,
    /// False for a file that is not UTF-8: its bytes are read as Windows-1252.
    utf8: AtomicBool,
    index: RwLock<Index>,
    columns: AtomicU64,
    scanned: AtomicU64,
    cancel: AtomicBool,
    /// The most recently used block is the last one.
    cache: Mutex<Vec<Arc<Block>>>,
    /// The error of the last read, when it failed.
    unreadable: Mutex<Option<String>>,
    /// Rows changed by the user and not saved yet.
    edits: RwLock<BTreeMap<u64, Vec<String>>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellPos {
    pub row: u64,
    pub column: usize,
}

/// The number of a row and all its cells.
pub type Row = (u64, Vec<String>);

/// Reads a table from the clipboard, where tabs separate the cells.
pub fn parse_table(text: &str) -> Vec<Vec<String>> {
    let bytes = text.as_bytes();

    split_rows(bytes, Format::Csv { delimiter: b'\t' }, true)
        .into_iter()
        .map(|row| {
            let row = &bytes[row];

            fields(row, b'\t')
                .into_iter()
                .map(|f| String::from_utf8_lossy(&unquote(&row[f])).into_owned())
                .collect()
        })
        .collect()
}

/// Picks the delimiter that splits the first rows most evenly. `whole` says that the last row in the
/// sample is complete, also without a line end.
pub fn detect_delimiter(sample: &[u8], whole: bool) -> u8 {
    b",;\t|"
        .iter()
        .copied()
        .max_by_key(|&d| {
            let rows = split_rows(sample, Format::Csv { delimiter: d }, whole);
            let mut counts = rows.iter().filter(|r| !r.is_empty()).take(20);
            let count = |r: &Range<usize>| fields(&sample[r.clone()], d).len() - 1;
            let first = counts.next().map_or(0, count);
            let same = counts.filter(|r| count(r) == first && first > 0).count();

            (same, first, d == b',')
        })
        .unwrap_or(b',')
}

/// The end of the quoted part at the start of a field, after its closing quote.
fn quoted_end(field: &[u8]) -> Option<usize> {
    if field.first() != Some(&b'"') {
        return None;
    }

    let mut at = 1;

    loop {
        at += memchr::memchr(b'"', &field[at..])? + 1;

        if field.get(at) != Some(&b'"') {
            return Some(at);
        }

        at += 1;
    }
}

/// Splits a row into its fields, with their quotes. A quote counts only at the start of a field.
fn fields(row: &[u8], delimiter: u8) -> Vec<Range<usize>> {
    let mut fields = Vec::new();
    let mut start = 0;

    loop {
        let after = start + quoted_end(&row[start..]).unwrap_or(0);
        let end = memchr::memchr(delimiter, &row[after..]).map_or(row.len(), |i| after + i);
        fields.push(start..end);

        if end == row.len() {
            return fields;
        }

        start = end + 1;
    }
}

/// The value of a field without its quotes.
fn unquote(field: &[u8]) -> Cow<'_, [u8]> {
    let Some(end) = quoted_end(field) else {
        return Cow::Borrowed(field);
    };

    let inner = &field[1..end - 1];

    if end == field.len() && memchr::memchr(b'"', inner).is_none() {
        return Cow::Borrowed(inner);
    }

    let mut value = Vec::with_capacity(field.len());
    let mut from = 0;

    while let Some(i) = memchr::memchr(b'"', &inner[from..]) {
        value.extend_from_slice(&inner[from..=from + i]);
        // Two quotes stand for one.
        from += i + 2;
    }

    value.extend_from_slice(&inner[from..]);
    value.extend_from_slice(&field[end..]);

    Cow::Owned(value)
}

/// Finds the row ends in a stream of chunks. The result does not depend on the size of the chunks.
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
                let quote = memchr::memchr(b'"', &chunk[at..]);
                let reach = base + quote.map_or(chunk.len(), |i| at + i) as u64;

                if reach - self.opened > MAX_FIELD {
                    return self.give_up_quote();
                }

                let Some(i) = quote else {
                    break;
                };

                at += i + 1;
                self.in_quotes = false;
                self.closed = true;
                continue;
            }

            if std::mem::take(&mut self.closed) && chunk[at] == b'"' {
                self.in_quotes = true;
                at += 1;
                continue;
            }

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

        None
    }

    /// At the end of the data, an open quote is a plain character too.
    fn finish(&mut self) -> Option<u64> {
        if self.in_quotes {
            self.give_up_quote()
        } else {
            None
        }
    }

    fn give_up_quote(&mut self) -> Option<u64> {
        self.in_quotes = false;
        self.closed = false;
        self.previous = b'"';

        Some(self.opened + 1)
    }
}

/// The complete rows in `bytes` without their line ends. With `rest`, what follows the last line end
/// is a row too.
fn split_rows(bytes: &[u8], format: Format, rest: bool) -> Vec<Range<usize>> {
    let mut splitter = Splitter::new(format);
    let mut ends = Vec::new();
    let mut from = 0;

    while from <= bytes.len() {
        let again = splitter
            .feed(&bytes[from..], from as u64, |end| ends.push(end as usize))
            .or_else(|| splitter.finish());

        let Some(at) = again else {
            break;
        };

        from = at as usize;
    }

    if rest && ends.last().copied().unwrap_or(0) < bytes.len() {
        ends.push(bytes.len());
    }

    let mut start = 0;

    ends.into_iter()
        .map(|end| {
            let row = &bytes[start..end];
            let row = row.strip_suffix(b"\n").unwrap_or(row);
            let row = row.strip_suffix(b"\r").unwrap_or(row);
            let range = start..start + row.len();
            start = end;

            range
        })
        .collect()
}

/// Checks the encoding chunk by chunk.
struct Utf8Check {
    /// The start of a character that the previous chunk cut.
    rest: Vec<u8>,
    checked: u64,
    /// A character outside of ASCII was seen, so the file is UTF-8 even when something is broken.
    certain: bool,
}

impl Utf8Check {
    /// False when the bytes are not UTF-8. A chunk that was seen already is skipped.
    fn feed(&mut self, chunk: &[u8], base: u64) -> bool {
        let end = base + chunk.len() as u64;
        let new = &chunk[(self.checked.max(base).min(end) - base) as usize..];
        self.checked = self.checked.max(end);

        if self.rest.is_empty() && new.is_ascii() {
            return true;
        }

        let mut bytes = std::mem::take(&mut self.rest);
        bytes.extend_from_slice(new);

        match std::str::from_utf8(&bytes) {
            Ok(_) => {
                self.certain = true;
                true
            }
            Err(error) => {
                let valid = error.valid_up_to();
                self.certain |= !bytes[..valid].is_ascii();

                if error.error_len().is_some() {
                    return false;
                }

                self.rest = bytes.split_off(valid);

                true
            }
        }
    }
}

fn read_at(file: &File, mut bytes: &mut [u8], mut offset: u64) -> io::Result<()> {
    while !bytes.is_empty() {
        #[cfg(windows)]
        let read = std::os::windows::fs::FileExt::seek_read(file, bytes, offset)?;
        #[cfg(unix)]
        let read = std::os::unix::fs::FileExt::read_at(file, bytes, offset)?;

        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "The file became shorter.",
            ));
        }

        bytes = &mut bytes[read..];
        offset += read as u64;
    }

    Ok(())
}

impl RowFile {
    /// Opens the file. `format` None means CSV with a detected delimiter. Call `scan` afterwards.
    pub fn open(path: &Path, format: Option<Format>) -> io::Result<Self> {
        let file = File::open(path)?;
        let meta = file.metadata()?;
        let size = meta.len();
        let mut sample = vec![0; size.min(CHUNK as u64) as usize];
        read_at(&file, &mut sample, 0)?;
        let bom = if sample.starts_with(b"\xEF\xBB\xBF") { 3 } else { 0 };
        let start = Mark {
            offset: bom as u64,
            row: 0,
        };
        let utf8 = match std::str::from_utf8(&sample) {
            Ok(_) => true,
            // As in the scan, a BOM or a character outside of ASCII before the broken byte means
            // UTF-8. The sample can also end in the middle of a character.
            Err(error) => {
                !sample[..error.valid_up_to()].is_ascii()
                    || error.error_len().is_none() && size > sample.len() as u64
            }
        };
        let format = format.unwrap_or_else(|| {
            let start = &sample[bom..sample.len().min(65536)];
            // The first row can be longer than that.
            let part = if start.contains(&b'\n') {
                start
            } else {
                &sample[bom..]
            };
            let whole = !part.contains(&b'\n') || part.len() + bom == size as usize;

            Format::Csv {
                delimiter: detect_delimiter(part, whole),
            }
        });

        Ok(Self {
            path: path.to_owned(),
            file,
            stamp: Stamp::from_metadata(&meta),
            size,
            format,
            uncertain: AtomicBool::new(false),
            open_quote: OnceLock::new(),
            utf8: AtomicBool::new(utf8),
            index: RwLock::new(Index {
                marks: vec![start],
                gap: GAP,
                end: start,
                state: State::Scanning,
            }),
            columns: AtomicU64::new(1),
            scanned: AtomicU64::new(0),
            cancel: AtomicBool::new(false),
            cache: Mutex::default(),
            unreadable: Mutex::default(),
            edits: RwLock::default(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The version of the file that is shown.
    pub fn stamp(&self) -> Option<Stamp> {
        self.stamp
    }

    /// Finds all rows. Runs on its own thread; `progress` is called now and then.
    pub fn scan(&self, mut progress: impl FnMut()) {
        let state = match self.scan_rows(&mut progress) {
            Ok(true) => State::Done,
            Ok(false) => return,
            Err(error) => State::Failed(error.to_string()),
        };
        self.index.write().unwrap().state = state;
        progress();
    }

    /// False when it was cancelled.
    fn scan_rows(&self, progress: &mut impl FnMut()) -> io::Result<bool> {
        let (mut end, mut gap) = {
            let index = self.index.read().unwrap();
            (index.end, index.gap)
        };
        let mut chunk = vec![0; CHUNK];
        let mut splitter = Splitter::new(self.format);
        let mut encoding = Utf8Check {
            rest: Vec::new(),
            checked: 0,
            // It starts after a BOM, when there is one.
            certain: end.offset > 0,
        };
        let mut offset = end.offset;
        let mut last = end;
        let mut marks = Vec::new();

        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Ok(false);
            }

            let bytes = &mut chunk[..(self.size - offset).min(CHUNK as u64) as usize];
            read_at(&self.file, bytes, offset)?;
            let at_end = offset + bytes.len() as u64 == self.size;
            let valid = encoding.feed(bytes, offset) && (!at_end || encoding.rest.is_empty());

            if !valid && !encoding.certain {
                self.utf8.store(false, Ordering::Release);
            }

            let mut again = splitter.feed(bytes, offset, |offset| {
                end = Mark {
                    offset,
                    row: end.row + 1,
                };

                if gap.is_reached(last, end) {
                    marks.push(end);
                    last = end;
                }
            });

            if again.is_some() {
                self.uncertain.store(true, Ordering::Relaxed);
            } else if at_end {
                again = splitter.finish();

                if again.is_some() {
                    let _ = self.open_quote.set(end.row);
                }
            }

            offset = again.unwrap_or(offset + bytes.len() as u64);
            let finished = at_end && again.is_none();

            // The last row may have no line end.
            if finished && end.offset < self.size {
                end = Mark {
                    offset: self.size,
                    row: end.row + 1,
                };
            }

            let first = {
                let mut index = self.index.write().unwrap();
                let first = index.end.row == 0;
                index.add(&mut marks, end);
                gap = index.gap;
                first
            };
            self.scanned.store(offset, Ordering::Relaxed);

            if finished {
                return Ok(true);
            }

            if first || offset % (64 * CHUNK as u64) < CHUNK as u64 {
                progress();
            }
        }
    }

    /// The cell at a place in a line of the decoded text. None when it is not known.
    pub fn cell_at_line(&self, line: usize, spot: &Spot) -> Option<CellPos> {
        let start = self.index.read().unwrap().marks[0].offset;
        let mut offset = start;

        if line > 0 {
            let mut chunk = vec![0; CHUNK];
            let mut left = line;

            offset = loop {
                let count = (self.size - offset).min(CHUNK as u64) as usize;

                if count == 0 {
                    return None;
                }

                read_at(&self.file, &mut chunk[..count], offset).ok()?;

                if let Some(i) = memchr::memchr_iter(b'\n', &chunk[..count]).nth(left - 1) {
                    break offset + i as u64 + 1;
                }

                left -= memchr::memchr_iter(b'\n', &chunk[..count]).count();
                offset += count as u64;
            };
        }

        let row = {
            let index = self.index.read().unwrap();
            let next = index.marks.partition_point(|m| m.offset <= offset);

            index.marks[next.checked_sub(1)?].row
        };
        let raw = self.read_raw(row).ok()?;
        let at = (offset - raw.offset) as usize;
        let i = raw.rows.partition_point(|r| r.start <= at).checked_sub(1)?;
        let range = raw.rows[i].clone();
        let mut column = 0;

        if let Format::Csv { delimiter } = self.format {
            let bytes = &raw.bytes[range.clone()];
            let mut from = at.min(range.end) - range.start;
            let fields = fields(bytes, delimiter);
            column = fields.partition_point(|f| f.start <= from).checked_sub(1)?;
            // The text between the start and the field, in the unit of the place.
            let mut passed = 0;

            for (index, field) in fields.iter().enumerate().skip(column + 1) {
                let text = self.decode(&bytes[from..field.start]);
                from = field.start;
                let wanted = match spot {
                    Spot::Bytes(range) => {
                        passed += text.len();
                        range.start
                    }
                    Spot::Column(column) => {
                        passed += text.chars().count();
                        *column
                    }
                };

                if passed > wanted {
                    break;
                }

                column = index;
            }
        }

        Some(CellPos {
            row: raw.first + i as u64,
            column,
        })
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_done(&self) -> bool {
        self.index.read().unwrap().state == State::Done
    }

    pub fn is_scanning(&self) -> bool {
        self.index.read().unwrap().state == State::Scanning
    }

    /// Why some rows are missing or cannot be shown.
    pub fn problem(&self) -> Option<String> {
        self.failure().or_else(|| self.unreadable.lock().unwrap().clone())
    }

    /// Why the file could not be read to its end.
    fn failure(&self) -> Option<String> {
        match &self.index.read().unwrap().state {
            State::Failed(error) => Some(error.clone()),
            _ => None,
        }
    }

    /// Scanned part, from 0 to 1.
    pub fn progress(&self) -> f32 {
        if !self.is_scanning() {
            return 1.0;
        }

        self.scanned.load(Ordering::Relaxed) as f32 / self.size.max(1) as f32
    }

    pub fn rows(&self) -> u64 {
        self.index.read().unwrap().end.row
    }

    /// The most columns seen so far.
    pub fn columns(&self) -> usize {
        self.columns.load(Ordering::Relaxed) as usize
    }

    fn decode<'a>(&self, bytes: &'a [u8]) -> Cow<'a, str> {
        if self.utf8.load(Ordering::Acquire) {
            String::from_utf8_lossy(bytes)
        } else {
            encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes).0
        }
    }

    /// Reads the rows between the two marks around `row`.
    fn read_raw(&self, row: u64) -> io::Result<Raw> {
        let (from, to, limit) = {
            let index = self.index.read().unwrap();

            if row >= index.end.row {
                return Err(io::Error::other("There is no such row."));
            }

            let next = index.marks.partition_point(|m| m.row <= row);
            let to = index.marks.get(next).copied().unwrap_or(index.end);

            // Only the last row between two marks can be longer than this.
            (index.marks[next - 1], to, 2 * index.gap.bytes + MAX_ROW)
        };
        let length = (to.offset - from.offset).min(limit);
        let mut bytes = vec![0; length as usize];
        read_at(&self.file, &mut bytes, from.offset)?;
        let cut = length < to.offset - from.offset;
        let count = (to.row - from.row) as usize;
        let mut rows = split_rows(&bytes, self.format, true);

        if cut && rows.len() >= count {
            rows.truncate(count);
            rows[count - 1].end = bytes.len();
        }

        if rows.len() != count {
            return Err(io::Error::other("Another program changed this file."));
        }

        Ok(Raw {
            first: from.row,
            offset: from.offset,
            bytes,
            rows,
            cut,
        })
    }

    fn read_block(&self, row: u64) -> io::Result<Block> {
        let utf8 = self.utf8.load(Ordering::Acquire);
        let raw = self.read_raw(row)?;
        let mut block = Block {
            first: raw.first,
            utf8,
            cut: Vec::new(),
            text: String::with_capacity(raw.bytes.len()),
            ends: Vec::new(),
            rows: Vec::new(),
        };
        let mut widest = 0;

        let last = raw.rows.len() - 1;

        for (i, range) in raw.rows.into_iter().enumerate() {
            let row = &raw.bytes[range];

            if row.len() as u64 > MAX_ROW || raw.cut && i == last {
                block.cut.push(i);
            }

            let row = &row[..row.len().min(MAX_ROW as usize)];

            match self.format {
                Format::Lines => {
                    block.text.push_str(&self.decode(row));
                    block.ends.push(block.text.len() as u32);
                }
                Format::Csv { delimiter } => {
                    for field in fields(row, delimiter) {
                        block.text.push_str(&self.decode(&unquote(&row[field])));
                        block.ends.push(block.text.len() as u32);
                    }
                }
            }

            block.rows.push(block.ends.len() as u32);
            widest = widest.max(block.cells(block.rows.len() - 1).len());
        }

        self.columns.fetch_max(widest as u64, Ordering::Relaxed);

        Ok(block)
    }

    fn block(&self, row: u64) -> io::Result<Arc<Block>> {
        let mut cache = self.cache.lock().unwrap();
        let utf8 = self.utf8.load(Ordering::Acquire);
        cache.retain(|b| b.utf8 == utf8);

        if let Some(at) = cache.iter().position(|b| (b.first..b.end()).contains(&row)) {
            let block = cache.remove(at);
            cache.push(block.clone());

            return Ok(block);
        }

        let block = self.read_block(row).map(Arc::new);
        *self.unreadable.lock().unwrap() = block.as_ref().err().map(io::Error::to_string);
        let block = block?;
        // While the scan runs, the last block grows: the new one takes the place of the old one.
        cache.retain(|b| b.end() <= block.first || b.first >= block.end());
        cache.push(block.clone());
        let mut size: usize = cache.iter().map(|b| b.memory()).sum();

        while (size > MAX_CACHE || cache.len() > MAX_BLOCKS) && cache.len() > 1 {
            size -= cache.remove(0).memory();
        }

        Ok(block)
    }

    /// Calls `f` with each cell of a row, left to right. A row that cannot be read has no cells.
    pub fn for_each_cell(&self, row: u64, mut f: impl FnMut(usize, &str)) {
        if let Some(cells) = self.edits.read().unwrap().get(&row) {
            cells.iter().enumerate().for_each(|(i, cell)| f(i, cell));
            return;
        }

        if let Ok(block) = self.block(row) {
            let cells = block.cells((row - block.first) as usize);
            cells.enumerate().for_each(|(i, cell)| f(i, block.text(cell)));
        }
    }

    pub fn cell(&self, row: u64, column: usize) -> String {
        let mut text = String::new();
        self.for_each_cell(row, |i, cell| {
            if i == column {
                text = cell.to_owned();
            }
        });

        text
    }

    /// The cells of a row as they are in the file. An error when they are not known completely.
    fn stored_row(&self, row: u64) -> io::Result<Vec<String>> {
        let block = self.block(row)?;
        let index = (row - block.first) as usize;

        if block.cut.contains(&index) {
            return Err(io::Error::other(TOO_LONG));
        }

        Ok(block.cells(index).map(|c| block.text(c).to_owned()).collect())
    }

    pub fn is_edited(&self) -> bool {
        !self.edits.read().unwrap().is_empty()
    }

    pub fn is_row_edited(&self, row: u64) -> bool {
        self.edits.read().unwrap().contains_key(&row)
    }

    /// Changes cells, all or none. Returns the rows as they were.
    pub fn set_cells(&self, changes: Vec<(u64, usize, String)>) -> io::Result<Vec<Row>> {
        let mut rows: BTreeMap<u64, Vec<String>> = BTreeMap::new();

        for (row, column, text) in changes {
            if let std::collections::btree_map::Entry::Vacant(entry) = rows.entry(row) {
                entry.insert(self.row(row)?);
            }

            let cells = rows.get_mut(&row).unwrap();

            if cells.len() <= column {
                cells.resize(column + 1, String::new());
            }

            cells[column] = text;
        }

        self.set_rows(rows.into_iter().collect())
    }

    /// Replaces rows, all or none. Returns the rows as they were.
    pub fn set_rows(&self, rows: Vec<Row>) -> io::Result<Vec<Row>> {
        if self.uncertain.load(Ordering::Relaxed) {
            return Err(io::Error::other(
                "A quoted cell in this file is longer than 1 MB, or its quote never closes. \
                 The rows are not certain, so the table is read-only.",
            ));
        }

        let mut old = Vec::with_capacity(rows.len());
        let mut as_stored = Vec::with_capacity(rows.len());

        for (row, cells) in &rows {
            old.push((*row, self.row(*row)?));
            let same = self.stored_row(*row)? == *cells;

            if !same {
                self.check_size(cells)?;
            }

            as_stored.push(same);
            self.columns.fetch_max(cells.len() as u64, Ordering::Relaxed);
        }

        let mut edits = self.edits.write().unwrap();

        for ((row, cells), as_stored) in rows.into_iter().zip(as_stored) {
            if as_stored {
                edits.remove(&row);
            } else {
                edits.insert(row, cells);
            }
        }

        Ok(old)
    }

    /// What is written must be read again as the same row.
    fn check_size(&self, cells: &[String]) -> io::Result<()> {
        // With quotes around it, and each quote in it twice.
        let sizes = cells
            .iter()
            .map(|c| (c.len() + c.matches('"').count() + 3) as u64);

        if sizes.clone().any(|size| size > MAX_FIELD) {
            return Err(io::Error::other("A cell can have at most 1 MB of text."));
        }

        if sizes.sum::<u64>() > MAX_ROW {
            return Err(io::Error::other("A row can have at most 4 MB of text."));
        }

        Ok(())
    }

    /// All cells of a row, or an error when they are not known completely.
    pub fn row(&self, row: u64) -> io::Result<Vec<String>> {
        let edited = self.edits.read().unwrap().get(&row).cloned();

        edited.map_or_else(|| self.stored_row(row), Ok)
    }

    /// All changed rows with all their cells, for the recovery after a crash.
    pub fn edited_rows(&self) -> Vec<Row> {
        let edits = self.edits.read().unwrap();

        edits.iter().map(|(row, cells)| (*row, cells.clone())).collect()
    }

    fn encode_cell(&self, cell: &str, delimiter: u8, out: &mut Vec<u8>) -> io::Result<()> {
        let quoted;
        // At the start of the file, U+FEFF without quotes would be read as the byte order mark.
        let special = cell.starts_with('\u{feff}') || cell.contains([delimiter as char, '"', '\n', '\r']);
        let text = if special {
            quoted = format!("\"{}\"", cell.replace('"', "\"\""));
            &quoted
        } else {
            cell
        };

        if self.utf8.load(Ordering::Acquire) {
            out.extend_from_slice(text.as_bytes());
            return Ok(());
        }

        let (bytes, _, unmappable) = encoding_rs::WINDOWS_1252.encode(text);

        if unmappable {
            return Err(io::Error::other(format!(
                "This file uses the old Windows-1252 encoding, which has no code for a character in: {cell}",
            )));
        }

        out.extend_from_slice(&bytes);

        Ok(())
    }

    /// The bytes of a changed row. Cells that did not change keep their bytes.
    fn encode_row(&self, old: &[u8], cells: &[String], delimiter: u8) -> io::Result<Vec<u8>> {
        let stored = fields(old, delimiter);
        let mut row = Vec::new();

        for (i, cell) in cells.iter().enumerate() {
            if i > 0 {
                row.push(delimiter);
            }

            // A quote that never closes would swallow what follows it now.
            let is_open = |raw: &[u8]| raw.starts_with(b"\"") && quoted_end(raw).is_none();

            match stored.get(i).map(|f| &old[f.clone()]) {
                Some(raw) if self.decode(&unquote(raw)) == *cell => {
                    if is_open(raw) {
                        row.push(b'"');
                        for part in raw.split_inclusive(|&b| b == b'"') {
                            row.extend_from_slice(part);

                            if part.ends_with(b"\"") {
                                row.push(b'"');
                            }
                        }

                        row.push(b'"');
                    } else {
                        row.extend_from_slice(raw);
                    }
                }
                _ => self.encode_cell(cell, delimiter, &mut row)?,
            }
        }

        // An empty line would not count as a row everywhere.
        if row.is_empty() {
            row.extend_from_slice(b"\"\"");
        }

        Ok(row)
    }

    /// Whether the bytes that were read first are still there. A program that replaces the file as a
    /// whole leaves them alone, one that writes into it does not.
    pub fn is_intact(&self) -> bool {
        let meta = self.file.metadata();

        meta.is_ok_and(|m| Stamp::from_metadata(&m) == self.stamp)
    }

    fn check_version(&self) -> io::Result<()> {
        if self.is_intact() {
            return Ok(());
        }

        Err(io::Error::other(
            "Another program changed this file, so the rows are not where they were. Open the file again.",
        ))
    }

    fn copy(&self, range: Range<u64>, out: &mut impl Write) -> io::Result<()> {
        let mut chunk = vec![0; (range.end - range.start).min(CHUNK as u64) as usize];
        let mut at = range.start;

        while at < range.end {
            let count = (range.end - at).min(CHUNK as u64) as usize;
            read_at(&self.file, &mut chunk[..count], at)?;
            out.write_all(&chunk[..count])?;
            at += count as u64;
        }

        Ok(())
    }

    /// Writes the file with the edited rows. All other bytes stay as they are. Returns the new file,
    /// or None when another program changed it right after that.
    pub fn save(&self, path: &Path, expect: Expect) -> io::Result<Option<Self>> {
        let Format::Csv { delimiter } = self.format else {
            return Err(io::Error::other("This file is read-only."));
        };

        if let Some(error) = self.failure() {
            return Err(io::Error::other(error));
        }

        if !self.is_done() {
            return Err(io::Error::other(
                "The file is still loading. Try again when it is done.",
            ));
        }

        let edits = self.edits.read().unwrap();
        let mut edits = Cow::Borrowed(&*edits);

        // A quote that a later row gets now would close the open one, and join the rows between
        // them. So its row is written again too, with that quote closed.
        if let Some(&row) = self.open_quote.get()
            && !edits.contains_key(&row)
            && edits.range(row..).next().is_some()
        {
            let cells = self.stored_row(row)?;
            edits.to_mut().insert(row, cells);
        }

        self.check_version()?;
        // How much longer the file became up to and including each changed row.
        let mut growth: Vec<(u64, i64)> = Vec::new();

        let stamp = files::write_with(path, expect, |file| {
            let mut out = BufWriter::with_capacity(CHUNK, file);
            let mut raw: Option<Raw> = None;
            let mut copied = 0;

            for (&row, cells) in edits.iter() {
                if raw.as_ref().is_none_or(|r| row >= r.first + r.rows.len() as u64) {
                    raw = Some(self.read_raw(row)?);
                }

                let raw = raw.as_ref().unwrap();
                let range = raw.rows[(row - raw.first) as usize].clone();
                let new = self.encode_row(&raw.bytes[range.clone()], cells, delimiter)?;
                self.copy(copied..raw.offset + range.start as u64, &mut out)?;
                out.write_all(&new)?;
                copied = raw.offset + range.end as u64;
                let before = growth.last().map_or(0, |g| g.1);
                growth.push((row, before + new.len() as i64 - range.len() as i64));
            }

            self.copy(copied..self.size, &mut out)?;
            out.flush()?;

            self.check_version()
        })?;

        let mut new = Self::open(path, Some(self.format))?;

        if new.stamp != stamp {
            return Ok(None);
        }

        let open_quote = self.open_quote.get().filter(|row| !edits.contains_key(row));
        new.open_quote = open_quote.map_or_else(OnceLock::new, |&row| row.into());
        new.uncertain
            .store(self.uncertain.load(Ordering::Relaxed), Ordering::Relaxed);
        new.utf8
            .store(self.utf8.load(Ordering::Acquire), Ordering::Release);
        new.columns.store(self.columns() as u64, Ordering::Relaxed);
        new.scanned.store(new.size, Ordering::Relaxed);
        *new.index.write().unwrap() = self.index.read().unwrap().moved(&growth);

        Ok(Some(new))
    }

    /// Finds the next cell that matches, after (or before) `from`; wraps around once and ends with
    /// `from` itself. Waits for the scan where it needs rows that are not known yet.
    pub fn find(
        &self,
        pattern: &regex::Regex,
        from: CellPos,
        forward: bool,
        cancel: &AtomicBool,
    ) -> io::Result<Option<CellPos>> {
        // The number of rows, once there are more than `row` or all are known.
        let rows_past = |row: u64| {
            loop {
                let (rows, scanning) = {
                    let index = self.index.read().unwrap();
                    (index.end.row, index.state == State::Scanning)
                };

                if rows > row || !scanning {
                    return Some(rows);
                }

                if cancel.load(Ordering::Relaxed) || self.cancel.load(Ordering::Relaxed) {
                    return None;
                }

                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let is_ahead = |p: &CellPos| {
            let (p, from) = ((p.row, p.column), (from.row, from.column));
            if forward { p > from } else { p < from }
        };
        let mut row = from.row;
        let mut wrapped = false;

        loop {
            if cancel.load(Ordering::Relaxed) {
                return Ok(None);
            }

            let Some(rows) = rows_past(row) else {
                return Ok(None);
            };

            if row >= rows {
                if wrapped || !forward {
                    return Ok(None);
                }

                (row, wrapped) = (0, true);
                continue;
            }

            let block = self.read_block(row)?;
            let mut hits = self.matches(&block, pattern).into_iter();
            let hit = match (forward, wrapped) {
                (true, false) => hits.find(is_ahead),
                (true, true) => hits.next(),
                (false, false) => hits.rfind(is_ahead),
                (false, true) => hits.next_back(),
            };

            if hit.is_some() {
                return Ok(hit);
            }

            if wrapped && (block.first..block.end()).contains(&from.row) {
                return Ok(None);
            }

            if forward {
                row = block.end();
            } else if block.first > 0 {
                row = block.first - 1;
            } else {
                // The last row is known when the scan is done.
                let Some(last) = rows_past(u64::MAX).and_then(|rows| rows.checked_sub(1)) else {
                    return Ok(None);
                };

                (row, wrapped) = (last, true);
            }
        }
    }

    fn matches(&self, block: &Block, pattern: &regex::Regex) -> Vec<CellPos> {
        let edits = self.edits.read().unwrap();
        let mut hits = Vec::new();

        for (i, row) in (block.first..block.end()).enumerate() {
            let mut check = |(column, text): (usize, &str)| {
                if pattern.is_match(text) {
                    hits.push(CellPos { row, column });
                }
            };

            match edits.get(&row) {
                Some(cells) => cells.iter().map(String::as_str).enumerate().for_each(&mut check),
                None => block
                    .cells(i)
                    .map(|c| block.text(c))
                    .enumerate()
                    .for_each(&mut check),
            }
        }

        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(name: &str, content: &[u8]) -> RowFile {
        let path = std::env::temp_dir().join(format!("kilat-rows-{name}-{}", std::process::id()));
        std::fs::write(&path, content).unwrap();
        let file = RowFile::open(&path, None).unwrap();
        file.scan(|| ());
        assert_eq!(file.failure(), None);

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
        assert_eq!(detect_delimiter(b"a;b;c\n1,5;2;3\n", false), b';');
        assert_eq!(detect_delimiter(b"a\tb\n1\t2\n", false), b'\t');
        assert_eq!(detect_delimiter(b"name\nx\n", false), b',');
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
        let changes = vec![(1, 1, "a;b".into()), (300, 1, "last \"one\"".into())];
        let old = file.set_cells(changes).unwrap();
        assert_eq!(
            old,
            [
                (1, vec!["0".to_owned(), "n0".into()]),
                (300, vec!["299".into(), "n299".into()])
            ]
        );
        assert_eq!(file.cell(1, 1), "a;b");
        let target = file.path().with_extension("out");
        file.save(&target, Expect::Anything).unwrap();
        let expected =
            text.replace("0;\"n0\"", "0;\"a;b\"")
                .replacen("299;\"n299\"", "299;\"last \"\"one\"\"\"", 1);
        // Row 1 is "0", and "10;", "20;" also end in `0;`, but their names differ.
        assert_eq!(std::fs::read_to_string(&target).unwrap(), expected);

        let edited = file.set_rows(old).unwrap();
        assert_eq!(edited[0], (1, vec!["0".to_owned(), "a;b".to_owned()]));
        assert!(!file.is_edited(), "the rows are as in the file again");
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
        lines.scan(|| ());
        assert_eq!(row(&lines, 0), ["café,1"]);
    }

    fn saved(file: &RowFile) -> Vec<u8> {
        let target = file.path().with_extension("out");
        file.save(&target, Expect::Anything).unwrap();

        std::fs::read(&target).unwrap()
    }

    #[test]
    fn rows_do_not_depend_on_the_chunks() {
        let mut seed = 7u32;
        let mut random = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) % n
        };

        for _ in 0..3000 {
            let bytes: Vec<u8> = (0..random(40))
                .map(|_| b"\"\"\n,ab\r"[random(7) as usize])
                .collect();
            let format = Format::Csv { delimiter: b',' };
            let whole = split_rows(&bytes, format, true);
            let mut splitter = Splitter::new(format);
            let (mut ends, mut at) = (Vec::new(), 0);

            loop {
                let size = (1 + random(5) as usize).min(bytes.len() - at);
                let again = splitter
                    .feed(&bytes[at..at + size], at as u64, |end| ends.push(end as usize))
                    .or_else(|| {
                        if at + size == bytes.len() {
                            splitter.finish()
                        } else {
                            None
                        }
                    });

                match again {
                    Some(next) => at = next as usize,
                    None if at + size == bytes.len() => break,
                    None => at += size,
                }
            }

            let complete = ends.len() + (ends.last().copied().unwrap_or(0) < bytes.len()) as usize;
            assert_eq!(whole.len(), complete, "{:?}", String::from_utf8_lossy(&bytes));

            for (row, start) in whole.iter().zip([0].iter().chain(&ends)) {
                assert_eq!(row.start, *start);
            }
        }
    }

    #[test]
    fn untouched_cells_keep_their_bytes() {
        // Text after a quote, a quote that never closes, and a broken character.
        let file = open("bytes", b"\"q\"tail,2\r\n\"a\",\"open,\xC3\xA9\xFF,x");
        file.set_cells(vec![(1, 3, "new".into()), (0, 1, String::new())])
            .unwrap();
        assert_eq!(saved(&file), b"\"q\"tail,\r\n\"a\",\"\"\"open\",\xC3\xA9\xFF,new");
    }

    #[test]
    fn the_last_cell_can_be_emptied() {
        let file = open("empty", b"a\nb");
        file.set_cells(vec![(1, 0, String::new())]).unwrap();
        assert_eq!(saved(&file), b"a\n\"\"");
        assert_eq!(file.columns(), 1);
    }

    #[test]
    fn an_old_encoding_is_noticed_late_in_the_file() {
        let mut bytes = b"plain,text\n".repeat(200_000);
        bytes.extend_from_slice(b"caf\xE9,x\n");
        let file = open("late", &bytes);
        assert_eq!(row(&file, 200_000), ["caf\u{e9}", "x"]);
        file.set_cells(vec![(200_000, 1, "\u{fc}".into())]).unwrap();
        assert!(saved(&file).ends_with(b"\ncaf\xE9,\xFC\n"));
        file.set_cells(vec![(0, 0, "\u{1F600}".into())]).unwrap();
        assert!(
            file.save(&file.path().with_extension("out"), Expect::Anything)
                .is_err()
        );
    }

    #[test]
    fn very_long_rows_are_shown_in_part_and_not_edited() {
        let mut bytes = b"a,b\n".to_vec();
        bytes.extend_from_slice(&b"x".repeat(9 << 20));
        bytes.extend_from_slice(b",end\nc,d\n");
        let file = open("long", &bytes);
        assert_eq!(file.rows(), 3);
        assert_eq!(row(&file, 1)[0].len() as u64, MAX_ROW);
        assert_eq!(row(&file, 2), ["c", "d"]);
        assert!(file.set_cells(vec![(1, 0, "y".into())]).is_err());
        file.set_cells(vec![(2, 0, "y".into())]).unwrap();
        assert!(saved(&file).ends_with(b"x,end\ny,d\n"));
    }

    #[test]
    fn a_changed_or_missing_source_is_never_mixed_in() {
        let file = open("mixed", b"a,b\ncc,d\n");
        file.set_cells(vec![(0, 0, "new".into())]).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(file.path(), b"aa,b\nc,d\n").unwrap();
        let target = file.path().with_extension("out");
        let _ = std::fs::remove_file(&target);
        assert!(file.save(&target, Expect::Anything).is_err());
        assert!(!target.exists());
        assert!(
            file.set_cells(vec![(7, 0, "x".into())]).is_err(),
            "there is no row 7"
        );
        assert_eq!(file.edited_rows().len(), 1);
    }

    #[test]
    fn the_index_stays_small() {
        let mut index = Index {
            marks: vec![Mark { offset: 0, row: 0 }],
            gap: GAP,
            end: Mark { offset: 0, row: 0 },
            state: State::Scanning,
        };

        for i in 0..300_000u64 {
            let end = Mark {
                offset: (i + 1) * 128,
                row: (i + 1) * 64,
            };

            if index.gap.is_reached(*index.marks.last().unwrap(), end) {
                index.add(&mut vec![end], end);
            }
        }

        assert!(index.marks.len() <= MAX_MARKS);
        assert_eq!(index.marks[0].row, 0);
        assert!(index.marks.is_sorted_by_key(|m| m.row));
        let widest = index.marks.windows(2).map(|w| w[1].row - w[0].row).max();
        assert!(widest.unwrap() < 2 * index.gap.rows);
    }

    #[test]
    fn a_single_match_is_found_where_the_search_started() {
        let file = open("single", b"a,b\nc,d\n");
        let pattern = regex::Regex::new("d").unwrap();
        let from = CellPos { row: 1, column: 1 };

        for forward in [true, false] {
            assert_eq!(
                file.find(&pattern, from, forward, &AtomicBool::new(false))
                    .unwrap(),
                Some(from)
            );
        }
    }

    #[test]
    fn rows_with_line_breaks_do_not_confuse_the_detection() {
        assert_eq!(
            detect_delimiter(b"a;b\n\"x,y\nz,w\n\";2\n\"p,q\";3\n", false),
            b';'
        );
    }

    #[test]
    fn the_rows_are_known_right_after_a_save() {
        let mut text = String::new();

        for i in 0..50_000 {
            text.push_str(&format!("{i},\"line\nname {i}\",x\n"));
        }

        let file = open("again", text.as_bytes());
        let long = "y".repeat(300_000);
        file.set_cells(vec![
            (3, 0, String::new()),
            (64, 1, long.clone()),
            (40_000, 1, "z,\n".into()),
        ])
        .unwrap();
        let target = file.path().with_extension("out");
        let new = file.save(&target, Expect::Anything).unwrap().unwrap();
        assert!(!new.is_edited());
        let fresh = RowFile::open(&target, None).unwrap();
        fresh.scan(|| ());
        assert_eq!((new.rows(), new.is_done()), (fresh.rows(), true));

        for i in (0..new.rows())
            .step_by(37)
            .chain([3, 63, 64, 65, 39_999, 40_000, 40_001])
        {
            assert_eq!(row(&new, i), row(&fresh, i), "row {i}");
        }

        assert_eq!(row(&new, 64)[1], long);
    }

    #[test]
    fn a_changed_row_never_swallows_its_neighbours() {
        let file = open("neighbours", b"1,2\n\"open,x");
        file.set_cells(vec![(1, 1, "a\"b".into())]).unwrap();
        let target = file.path().with_extension("out");
        let new = file.save(&target, Expect::Anything).unwrap().unwrap();
        assert_eq!(row(&new, 1), ["\"open", "a\"b"]);
    }

    #[test]
    fn one_row_without_a_line_end_shows_its_delimiter() {
        assert_eq!(row(&open("one-row", b"a;b"), 0), ["a", "b"]);
        let mut bytes = b"x".repeat(80_000);
        bytes.extend_from_slice(b"\ty\n1\t2\n");
        assert_eq!(row(&open("long-first", &bytes), 1), ["1", "2"]);
    }

    #[test]
    fn a_row_just_above_the_limit_is_not_edited() {
        for tail in [&b",keep\n"[..], b",\"k\"\"p\"\n", ",é\n".as_bytes()] {
            let mut bytes = b"a,".to_vec();
            bytes.extend_from_slice(&b"x".repeat(MAX_ROW as usize - 2));
            bytes.extend_from_slice(tail);
            bytes.extend_from_slice(b"c,d\n");
            let file = open("above", &bytes);
            assert_eq!(file.rows(), 2);
            assert!(file.set_cells(vec![(0, 0, "b".into())]).is_err());
            assert!(file.row(0).is_err());
            assert!(file.row(1).is_ok());
        }
    }

    #[test]
    fn a_table_with_uncertain_rows_is_not_edited() {
        let mut bytes = b"a,\"".to_vec();
        bytes.extend_from_slice(&b"line\n".repeat(300_000));
        bytes.extend_from_slice(b"\",end\nc,d\n");
        let file = open("uncertain", &bytes);
        let error = file.set_cells(vec![(0, 0, "b".into())]).unwrap_err();
        assert!(error.to_string().contains("read-only"));
    }

    #[test]
    fn a_change_that_could_not_be_read_again_is_refused() {
        let file = open("sizes", b"a,b,c,d,e,f\n1,2,3,4,5,6\n");
        let cell = |size: usize| "\n".repeat(size);
        assert!(file.set_cells(vec![(0, 0, cell(MAX_FIELD as usize))]).is_err());
        let wide = (0..6).map(|c| (0, c, cell(900_000))).collect();
        assert!(file.set_cells(wide).is_err());
        assert!(!file.is_edited());
        let fits = (0..4).map(|c| (0, c, cell(1_000_000))).collect();
        let old = file.set_cells(fits).unwrap();
        let target = file.path().with_extension("out");
        let new = file.save(&target, Expect::Anything).unwrap().unwrap();
        let fresh = RowFile::open(&target, None).unwrap();
        fresh.scan(|| ());
        assert_eq!((new.rows(), fresh.rows()), (2, 2));
        assert_eq!(row(&new, 1), ["1", "2", "3", "4", "5", "6"]);
        // An undo after the save.
        new.set_rows(old).unwrap();
        assert_eq!(row(&new, 0), ["a", "b", "c", "d", "e", "f"]);
    }

    #[test]
    fn empty_rows_do_not_fill_the_memory() {
        let file = open("sparse", &b"\n".repeat(200_000));

        for i in (0..200_000).step_by(64) {
            file.block(i).unwrap();
        }

        assert!(file.cache.lock().unwrap().len() <= MAX_BLOCKS);
    }

    #[test]
    fn a_line_of_the_search_leads_to_its_cell() {
        let file = open("lines", b"\xEF\xBB\xBFa,b\n\"x\ny\",\"p\nq\"\nlast,\xC3\xA9 z\n");
        let at = |line, byte: usize| {
            let cell = file.cell_at_line(line, &Spot::Bytes(byte..byte));

            cell.map(|c| (c.row, c.column))
        };
        assert_eq!(at(0, 2), Some((0, 1)));
        assert_eq!(at(1, 1), Some((1, 0)));
        assert_eq!(at(2, 0), Some((1, 0)));
        assert_eq!(at(2, 4), Some((1, 1)));
        assert_eq!(at(3, 0), Some((1, 1)));
        assert_eq!(at(4, 8), Some((2, 1)));
        assert_eq!(at(9, 0), None);

        let file = open("columns", b"\xC3\xA9,b\n");
        let at = |spot| file.cell_at_line(0, &spot).unwrap().column;
        assert_eq!((at(Spot::Bytes(2..2)), at(Spot::Bytes(3..3))), (0, 1));
        assert_eq!((at(Spot::Column(1)), at(Spot::Column(2))), (0, 1));

        // The first field of a very long row.
        let file = open("wide", "a,".repeat(500_000).as_bytes());
        let start = std::time::Instant::now();
        assert_eq!(file.cell_at_line(0, &Spot::Column(1)).unwrap().column, 0);
        assert_eq!(
            file.cell_at_line(0, &Spot::Column(600_000)).unwrap().column,
            300_000
        );
        assert!(start.elapsed().as_secs() < 5);
    }

    #[test]
    fn a_table_from_the_clipboard_keeps_its_cells() {
        assert_eq!(
            parse_table("a\t\"x\ny\"\r\n\r\n\"q\"\"\"\t\r\n"),
            [vec!["a", "x\ny"], vec![""], vec!["q\"", ""]]
        );
    }

    #[test]
    fn an_open_quote_is_not_closed_by_a_later_row() {
        let file = open("closed-off", b"a,b\nx,\"open\nc,d\n");
        assert_eq!(file.rows(), 3);
        file.set_cells(vec![(2, 0, "1,5".into())]).unwrap();
        let target = file.path().with_extension("out");
        let new = file.save(&target, Expect::Anything).unwrap().unwrap();
        let fresh = RowFile::open(&target, None).unwrap();
        fresh.scan(|| ());

        for saved in [&new, &fresh] {
            assert_eq!(saved.rows(), 3);
            assert_eq!(row(saved, 1), ["x", "\"open"]);
            assert_eq!(row(saved, 2), ["1,5", "d"]);
        }
    }

    #[test]
    fn an_open_quote_keeps_its_bytes() {
        let file = open("open-bytes", b"\xC3\xA9,b\n\"\xC3\xA9\xFF,x");
        file.set_cells(vec![(1, 1, "y".into())]).unwrap();
        assert_eq!(saved(&file), b"\xC3\xA9,b\n\"\"\"\xC3\xA9\xFF\",y");
    }

    #[test]
    fn one_broken_byte_does_not_change_the_encoding() {
        for bytes in [&b"caf\xC3\xA9,a\n\xFF,b\n"[..], b"\xEF\xBB\xBFa,a\n\xFF,b\n"] {
            let file = open("broken", bytes);
            file.set_cells(vec![(1, 1, "\u{e9}".into())]).unwrap();
            assert!(saved(&file).ends_with(b"\n\xFF,\xC3\xA9\n"));
        }
    }

    #[test]
    fn a_table_with_uncertain_rows_stays_read_only_after_a_save() {
        let mut bytes = b"a,\"".to_vec();
        bytes.extend_from_slice(&b"line\n".repeat(300_000));
        bytes.extend_from_slice(b"\",end\nc,d\n");
        let file = open("uncertain-save", &bytes);
        let target = file.path().with_extension("out");
        let new = file.save(&target, Expect::Anything).unwrap().unwrap();
        assert!(new.set_cells(vec![(0, 0, "b".into())]).is_err());
    }

    #[test]
    fn a_cell_that_starts_like_a_byte_order_mark_keeps_it() {
        let file = open("mark", b"a");
        file.set_cells(vec![(0, 0, "\u{feff}".into())]).unwrap();
        let target = file.path().with_extension("out");
        file.save(&target, Expect::Anything).unwrap();
        let fresh = RowFile::open(&target, None).unwrap();
        fresh.scan(|| ());
        assert_eq!(row(&fresh, 0), ["\u{feff}"]);
    }
}
