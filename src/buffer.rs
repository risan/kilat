//! The text of one open file: rope, selections, undo history and encoding.

use crate::files::{self, Expect, Stamp};
use crate::syntax::Lang;
use crop::Rope;
use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};
use std::io;
use std::ops::Range;
use std::path::Path;
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Sel {
    pub anchor: usize,
    pub head: usize,
    /// The x position that up and down try to keep.
    pub goal: Option<f32>,
}

impl Sel {
    pub fn caret(at: usize) -> Self {
        Self {
            anchor: at,
            head: at,
            goal: None,
        }
    }

    pub fn new(anchor: usize, head: usize) -> Self {
        Self {
            anchor,
            head,
            goal: None,
        }
    }

    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

#[derive(Clone, Debug)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

/// A place in a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spot {
    /// Bytes from the start of the line, which may go beyond its end.
    Bytes(Range<usize>),
    /// Characters before the place, as the user counts them.
    Column(usize),
}

/// Lines `line..line + removed` became `line..line + inserted`. Line `line` itself always changed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineChange {
    pub line: usize,
    pub removed: usize,
    pub inserted: usize,
}

struct Change {
    start: usize,
    removed: String,
    inserted: String,
}

struct Group {
    id: u64,
    changes: Vec<Change>,
    before: Vec<Sel>,
    after: Vec<Sel>,
    typing: bool,
    /// The format on the other side of this step, when the step changes it.
    format: Option<Format>,
    scope_before: Option<Range<usize>>,
    scope_after: Option<Range<usize>>,
}

/// What a file has besides its text.
#[derive(Clone, Debug, PartialEq)]
struct Format {
    encoding: &'static Encoding,
    bom: bool,
    eol: &'static str,
    indent: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
    Start,
    End,
}

pub const MAX_CARETS: usize = 10_000;

pub struct Buffer {
    rope: Rope,
    sels: Vec<Sel>,
    undo: Vec<Group>,
    redo: Vec<Group>,
    next_id: u64,
    saved_id: u64,
    version: u64,
    pub encoding: &'static Encoding,
    pub bom: bool,
    pub eol: &'static str,
    /// One level of indentation: a tab or some spaces.
    pub indent: String,
    /// The columns that a tab takes on the screen.
    pub tab_width: usize,
    /// The part of the text that a search is limited to. It moves along with the text around it.
    pub scope: Option<Range<usize>>,
    /// Consumed by the view to update its caches.
    pub line_changes: Vec<LineChange>,
}

pub fn decode(bytes: &[u8]) -> Option<(String, &'static Encoding, bool)> {
    if let Some((encoding, bom_len)) = Encoding::for_bom(bytes) {
        let (text, _, bad) = encoding
            .decode_without_bom_handling_and_without_replacement(&bytes[bom_len..])
            .map(|text| (text, encoding, false))
            .unwrap_or_else(|| ("".into(), encoding, true));

        if !bad {
            return Some((text.into_owned(), encoding, true));
        }

        return None;
    }

    if memchr::memchr(0, &bytes[..bytes.len().min(8192)]).is_some() {
        return None;
    }

    match std::str::from_utf8(bytes) {
        Ok(text) => Some((text.to_owned(), UTF_8, false)),
        Err(_) => {
            let (text, _) = WINDOWS_1252.decode_without_bom_handling(bytes);
            Some((text.into_owned(), WINDOWS_1252, false))
        }
    }
}

/// Decodes with an encoding that the user chose. None when a save would change the bytes, also when
/// they are no valid text in this encoding.
pub fn decode_as(bytes: &[u8], encoding: &'static Encoding) -> Option<(String, bool)> {
    let without_bom = bytes.strip_prefix(b"\xEF\xBB\xBF").filter(|_| encoding == UTF_8);
    let body = without_bom.unwrap_or(bytes);
    let text = encoding.decode_without_bom_handling_and_without_replacement(body)?;
    let (back, _, has_unknown) = encoding.encode(&text);

    (!has_unknown && *back == *body).then(|| (text.into_owned(), without_bom.is_some()))
}

fn detect_eol(text: &str) -> &'static str {
    let mut end = text.len().min(65536);

    while !text.is_char_boundary(end) {
        end -= 1;
    }

    let sample = &text.as_bytes()[..end];
    let lf = memchr::memchr_iter(b'\n', sample).count();
    let crlf = memchr::memmem::find_iter(sample, b"\r\n").count();

    if lf == 0 {
        if cfg!(windows) { "\r\n" } else { "\n" }
    } else if crlf * 2 > lf {
        "\r\n"
    } else {
        "\n"
    }
}

fn detect_indent(text: &str, lang: Lang) -> String {
    let mut tabs = 0;
    let mut widths = [0usize; 9];
    let mut previous = 0;

    for line in text.lines().take(2000) {
        if line.starts_with('\t') {
            tabs += 1;
            continue;
        }

        let spaces = line.len() - line.trim_start_matches(' ').len();

        if spaces == line.len() {
            continue;
        }

        let step = spaces.abs_diff(previous);

        if (2..=8).contains(&step) {
            widths[step] += 1;
        }

        previous = spaces;
    }

    let best = [4, 2, 8, 3]
        .into_iter()
        .max_by_key(|&w| (widths[w], w == 4))
        .unwrap_or(4);

    if tabs > widths.iter().sum::<usize>() || (tabs == 0 && widths[best] == 0 && lang == Lang::Go) {
        return "\t".into();
    }

    if widths[best] == 0 {
        return "    ".into();
    }

    " ".repeat(best)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn class(c: char) -> u8 {
    if c == '\n' || c == '\r' {
        3
    } else if c.is_whitespace() {
        0
    } else if is_word(c) {
        1
    } else {
        2
    }
}

impl Buffer {
    pub fn new(text: &str, lang: Lang) -> Self {
        Self {
            rope: Rope::from(text),
            sels: vec![Sel::default()],
            undo: Vec::new(),
            redo: Vec::new(),
            next_id: 1,
            saved_id: 0,
            version: 0,
            encoding: UTF_8,
            bom: false,
            eol: detect_eol(text),
            indent: detect_indent(text, lang),
            tab_width: 4,
            scope: None,
            line_changes: Vec::new(),
        }
    }

    /// None when the bytes are not text.
    pub fn from_bytes(bytes: &[u8], path: &Path) -> Option<(Self, Lang)> {
        let (text, encoding, bom) = decode(bytes)?;
        let lang = Lang::detect(path, text.lines().next().unwrap_or(""));
        let mut buffer = Self::new(&text, lang);
        buffer.encoding = encoding;
        buffer.bom = bom;

        Some((buffer, lang))
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    /// The text as it is now, for another thread. It shares the memory.
    pub fn snapshot(&self) -> Rope {
        self.rope.clone()
    }

    pub fn len(&self) -> usize {
        self.rope.byte_len()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.is_empty()
    }

    /// Changes with every edit, undo and redo.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn line_count(&self) -> usize {
        self.rope.line_len() + (self.is_empty() || self.rope.byte(self.len() - 1) == b'\n') as usize
    }

    pub fn line_of(&self, offset: usize) -> usize {
        self.rope.line_of_byte(offset.min(self.len()))
    }

    pub fn line_start(&self, line: usize) -> usize {
        if line >= self.rope.line_len() {
            self.len()
        } else {
            self.rope.byte_of_line(line)
        }
    }

    /// The end of the line without its line ending.
    pub fn line_end(&self, line: usize) -> usize {
        if line >= self.rope.line_len() {
            return self.len();
        }

        self.rope.byte_of_line(line) + self.rope.line(line).byte_len()
    }

    /// Replaces the content of `out` with the line, without its line ending.
    pub fn read_line(&self, line: usize, out: &mut String) {
        out.clear();

        if line < self.rope.line_len() {
            for chunk in self.rope.line(line).chunks() {
                out.push_str(chunk);
            }
        }
    }

    pub fn slice(&self, range: Range<usize>) -> String {
        self.rope.byte_slice(range).to_string()
    }

    pub fn sels(&self) -> &[Sel] {
        &self.sels
    }

    /// The selection that was made last; the view follows it.
    pub fn primary(&self) -> Sel {
        *self.sels.last().unwrap()
    }

    pub fn set_sels(&mut self, mut sels: Vec<Sel>) {
        let len = self.len();

        for sel in &mut sels {
            sel.anchor = self.boundary(sel.anchor.min(len));
            sel.head = self.boundary(sel.head.min(len));
        }

        let Some(&primary) = sels.last() else {
            return;
        };

        sels.sort_by_key(|s| (s.range().start, s.range().end));
        let mut merged: Vec<Sel> = Vec::with_capacity(sels.len());

        for sel in sels {
            if let Some(last) = merged.last_mut() {
                let (a, b) = (last.range(), sel.range());

                if b.start < a.end || (b.start == a.end && (a.is_empty() || b.is_empty())) {
                    let end = a.end.max(b.end);
                    let forward = if b.is_empty() {
                        last.head >= last.anchor
                    } else {
                        sel.head >= sel.anchor
                    };
                    *last = if forward {
                        Sel::new(a.start, end)
                    } else {
                        Sel::new(end, a.start)
                    };
                    continue;
                }
            }

            merged.push(sel);
        }

        // Keep the primary selection last; the others stay in order.
        if let Some(at) = merged.iter().position(|s| {
            let r = s.range();
            r.start <= primary.head && primary.head <= r.end
        }) {
            let sel = merged.remove(at);
            merged.push(sel);
        }

        self.sels = merged;
    }

    pub fn set_caret(&mut self, at: usize) {
        self.set_sels(vec![Sel::caret(at)]);
    }

    pub fn boundary(&self, mut at: usize) -> usize {
        while !self.rope.is_char_boundary(at) {
            at -= 1;
        }

        at
    }

    fn sorted_sels(&self) -> Vec<Sel> {
        let mut sels = self.sels.clone();
        sels.sort_by_key(|s| s.range().start);
        sels
    }

    pub fn is_dirty(&self) -> bool {
        self.undo.last().map_or(0, |g| g.id) != self.saved_id
    }

    pub fn mark_saved(&mut self) {
        self.saved_id = self.undo.last().map_or(0, |g| g.id);
    }

    /// The bytes for the disk. None when a character does not exist in the encoding.
    pub fn encode(&self) -> Option<Vec<u8>> {
        self.encode_as(self.encoding)
    }

    fn encode_as(&self, encoding: &'static Encoding) -> Option<Vec<u8>> {
        let text = self.text();

        if encoding == UTF_16LE || encoding == UTF_16BE {
            let little = encoding == UTF_16LE;
            let units = std::iter::once(0xFEFF)
                .filter(|_| self.bom)
                .chain(text.encode_utf16());

            return Some(
                units
                    .flat_map(|u| if little { u.to_le_bytes() } else { u.to_be_bytes() })
                    .collect(),
            );
        }

        if encoding == UTF_8 {
            if self.bom {
                let mut bytes = vec![0xEF, 0xBB, 0xBF];
                bytes.extend_from_slice(text.as_bytes());

                return Some(bytes);
            }

            return Some(text.into_bytes());
        }

        let (bytes, _, unmappable) = self.encoding.encode(&text);
        // Shift JIS writes a yen sign as the byte of a backslash, without an error.
        let comes_back = !unmappable && self.encoding.decode_without_bom_handling(&bytes).0 == text;

        comes_back.then(|| bytes.into_owned())
    }

    /// Writes the file. An error when a character does not fit the encoding; see `fits_encoding`.
    /// With `to_utf8`, the encoding changes when the file is written.
    pub fn save(&mut self, path: &Path, expect: Expect, to_utf8: bool) -> io::Result<Option<Stamp>> {
        let encoding = if to_utf8 { UTF_8 } else { self.encoding };
        let bytes = self
            .encode_as(encoding)
            .ok_or_else(|| io::Error::other("The encoding has no code for a character."))?;
        let stamp = files::write(path, expect, &bytes)?;
        self.encoding = encoding;
        self.mark_saved();

        Ok(stamp)
    }

    /// Whether the encoding of the file has codes for all characters.
    pub fn fits_encoding(&self) -> bool {
        let is_unicode = [UTF_8, UTF_16LE, UTF_16BE].contains(&self.encoding);

        is_unicode || self.encode().is_some()
    }

    fn splice(&mut self, range: Range<usize>, text: &str) -> String {
        let removed = self.slice(range.clone());
        let line = self.line_of(range.start);
        self.line_changes.push(LineChange {
            line,
            removed: memchr::memchr_iter(b'\n', removed.as_bytes()).count() + 1,
            inserted: memchr::memchr_iter(b'\n', text.as_bytes()).count() + 1,
        });
        self.rope.replace(range.clone(), text);

        if let Some(scope) = &mut self.scope {
            // Text that replaces an end of the scope is outside of it.
            let moved = |at: usize, inside: usize| {
                if at <= range.start {
                    at
                } else if range.end <= at {
                    at - range.len() + text.len()
                } else {
                    inside
                }
            };
            scope.start = moved(scope.start, range.start + text.len());
            scope.end = moved(scope.end, range.start).max(scope.start);
        }

        removed
    }

    /// Applies edits that are sorted and do not overlap, as one undo step.
    pub fn apply(&mut self, edits: Vec<Edit>, after: Vec<Sel>, typing: bool) {
        if edits.iter().all(|e| e.range.is_empty() && e.text.is_empty()) {
            self.set_sels(after);
        } else {
            self.apply_with(edits, after, typing, None);
        }
    }

    fn apply_with(&mut self, edits: Vec<Edit>, after: Vec<Sel>, typing: bool, format: Option<Format>) {
        let format = format.map(|format| self.swap_format(format));

        let before = self.sels.clone();
        let scope_before = self.scope.clone();
        let mut changes = Vec::with_capacity(edits.len());

        for edit in edits.into_iter().rev() {
            let start = edit.range.start;
            let removed = self.splice(edit.range, &edit.text);
            changes.push(Change {
                start,
                removed,
                inserted: edit.text,
            });
        }

        self.version += 1;
        self.redo.clear();
        self.set_sels(after);
        let after = self.sels.clone();

        if typing
            && let Some(last) = self.undo.last_mut()
            && last.typing
            && last.id != self.saved_id
            && last.after == before
            && last.scope_after == scope_before
        {
            match (last.changes.as_mut_slice(), changes.as_slice()) {
                // A typed word is one change, not one for each letter.
                ([old], [new]) if new.removed.is_empty() && new.start == old.start + old.inserted.len() => {
                    old.inserted.push_str(&new.inserted);
                }
                _ => last.changes.extend(changes),
            }

            last.after = after;
            last.scope_after = self.scope.clone();
            return;
        }

        let id = self.next_id;
        self.next_id += 1;
        self.undo.push(Group {
            id,
            changes,
            before,
            after,
            typing,
            format,
            scope_before,
            scope_after: self.scope.clone(),
        });
    }

    fn format(&self) -> Format {
        Format {
            encoding: self.encoding,
            bom: self.bom,
            eol: self.eol,
            indent: self.indent.clone(),
        }
    }

    /// Takes over a format and returns the one before.
    fn swap_format(&mut self, format: Format) -> Format {
        let old = self.format();
        self.encoding = format.encoding;
        self.bom = format.bom;
        self.eol = format.eol;
        self.indent = format.indent;

        old
    }

    pub fn undo(&mut self) -> bool {
        let Some(mut group) = self.undo.pop() else {
            return false;
        };

        // Moving the ends back is not enough: text that comes back at an end was inside or outside.
        let scope = (self.scope == group.scope_after).then(|| group.scope_before.clone());

        for change in group.changes.iter().rev() {
            self.splice(
                change.start..change.start + change.inserted.len(),
                &change.removed,
            );
        }

        group.typing = false;
        group.format = group.format.map(|format| self.swap_format(format));
        self.version += 1;
        self.set_sels(group.before.clone());
        self.scope = scope.unwrap_or(self.scope.take());
        self.redo.push(group);

        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(mut group) = self.redo.pop() else {
            return false;
        };

        group.format = group.format.map(|format| self.swap_format(format));
        let scope = (self.scope == group.scope_before).then(|| group.scope_after.clone());

        for change in &group.changes {
            self.splice(
                change.start..change.start + change.removed.len(),
                &change.inserted,
            );
        }

        self.version += 1;
        self.set_sels(group.after.clone());
        self.scope = scope.unwrap_or(self.scope.take());
        self.undo.push(group);

        true
    }

    /// Replaces the whole text after a change on disk, as an undo step that counts as saved.
    pub fn reload(&mut self, text: &str, encoding: &'static Encoding, bom: bool) {
        let old = self.text();
        let format = Format {
            encoding,
            bom,
            eol: detect_eol(text),
            indent: self.indent.clone(),
        };

        if old == text {
            self.swap_format(format);
        } else {
            let mut start = old.bytes().zip(text.bytes()).take_while(|(a, b)| a == b).count();

            while !old.is_char_boundary(start) || !text.is_char_boundary(start) {
                start -= 1;
            }

            let mut tail = old[start..]
                .bytes()
                .rev()
                .zip(text[start..].bytes().rev())
                .take_while(|(a, b)| a == b)
                .count();

            while !old.is_char_boundary(old.len() - tail) || !text.is_char_boundary(text.len() - tail) {
                tail -= 1;
            }

            let sels = self.sels.clone();
            let edit = Edit {
                range: start..old.len() - tail,
                text: text[start..text.len() - tail].to_owned(),
            };
            self.apply_with(vec![edit], sels, false, Some(format));
        }

        self.mark_saved();
    }

    /// Replaces every selection; `back` puts the carets that many bytes before the end of the new text.
    fn replace_sels(&mut self, typing: bool, mut f: impl FnMut(&Self, Sel) -> (Range<usize>, String, usize)) {
        let mut edits: Vec<Edit> = Vec::new();
        let mut after = Vec::new();
        let mut shift = 0isize;

        for sel in self.sorted_sels() {
            let (mut range, text, back) = f(self, sel);

            if let Some(last) = edits.last() {
                range.start = range.start.max(last.range.end);
                range.end = range.end.max(range.start);
            }

            let end = (range.start as isize + shift) as usize + text.len();
            after.push(Sel::caret(end - back));
            shift += text.len() as isize - range.len() as isize;
            edits.push(Edit { range, text });
        }

        self.apply(edits, after, typing);
    }

    fn char_after(&self, at: usize) -> Option<char> {
        (at < self.len())
            .then(|| self.rope.byte_slice(at..).chars().next())
            .flatten()
    }

    fn char_before(&self, at: usize) -> Option<char> {
        (at > 0)
            .then(|| self.rope.byte_slice(..at).chars().next_back())
            .flatten()
    }

    /// Typed text: closes brackets and quotes, and types over the ones it closed.
    pub fn type_text(&mut self, text: &str) {
        let mut chars = text.chars();
        let single = chars.next().filter(|_| chars.next().is_none());
        let typing = !text.starts_with(char::is_whitespace);

        let Some(c) = single else {
            self.insert(text);
            return;
        };

        let closer = match c {
            '(' => Some(')'),
            '[' => Some(']'),
            '{' => Some('}'),
            '"' => Some('"'),
            '\'' => Some('\''),
            '`' => Some('`'),
            _ => None,
        };

        if let Some(close) = closer
            && self.sels.iter().all(|s| !s.is_empty())
        {
            self.surround(c, close);
            return;
        }

        self.replace_sels(typing, |buffer, sel| {
            let next = buffer.char_after(sel.head);

            if sel.is_empty() && matches!(c, ')' | ']' | '}' | '"' | '\'' | '`') && next == Some(c) {
                return (sel.head..sel.head + 1, c.to_string(), 0);
            }

            if let Some(close) = closer {
                let room =
                    next.is_none_or(|n| n.is_whitespace() || matches!(n, ')' | ']' | '}' | ',' | ';' | '<'));
                let previous = buffer.char_before(sel.range().start);
                let quote_ok = c != close || previous.is_none_or(|p| !is_word(p) && p != c);

                if room && quote_ok {
                    return (sel.range(), format!("{c}{close}"), close.len_utf8());
                }
            }

            (sel.range(), c.to_string(), 0)
        });
    }

    fn surround(&mut self, open: char, close: char) {
        let mut edits = Vec::new();
        let mut after = Vec::new();

        for (i, sel) in self.sorted_sels().into_iter().enumerate() {
            let range = sel.range();
            let shift = i * 2 + 1;
            edits.push(Edit {
                range: range.start..range.start,
                text: open.to_string(),
            });
            edits.push(Edit {
                range: range.end..range.end,
                text: close.to_string(),
            });
            after.push(Sel::new(sel.anchor + shift, sel.head + shift));
        }

        self.apply(edits, after, false);
    }

    /// Inserts text as it is, for paste and the IME. Line endings become those of the file.
    pub fn insert(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\n', self.eol);
        let lines: Vec<&str> = text.split(self.eol).collect();
        let one_each = self.sels.len() > 1 && lines.len() == self.sels.len();
        let mut i = 0;

        self.replace_sels(false, |_, sel| {
            let piece = if one_each {
                lines[i].to_owned()
            } else {
                text.clone()
            };
            i += 1;

            (sel.range(), piece, 0)
        });
    }

    pub fn newline(&mut self) {
        let eol = self.eol;
        let unit = self.indent.clone();
        let mut line = String::new();

        self.replace_sels(false, |buffer, sel| {
            let range = sel.range();
            let row = buffer.line_of(range.start);
            buffer.read_line(row, &mut line);
            let column = range.start - buffer.line_start(row);
            let head = &line[..column.min(line.len())];
            let indent: String = head.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
            let previous = head.trim_end().chars().next_back();
            let next = buffer.char_after(range.end);
            let opens = matches!(previous, Some('{' | '[' | '(' | ':'));
            let pair = matches!(
                (previous, next),
                (Some('{'), Some('}')) | (Some('['), Some(']')) | (Some('('), Some(')'))
            );

            if pair {
                let tail = format!("{eol}{indent}");

                return (range, format!("{eol}{indent}{unit}{tail}"), tail.len());
            }

            let extra = if opens { unit.as_str() } else { "" };

            (range, format!("{eol}{indent}{extra}"), 0)
        });
    }

    pub fn delete(&mut self, motion: Motion) {
        let unit = self.indent.len();
        let spaces = self.indent.starts_with(' ');

        self.replace_sels(false, |buffer, sel| {
            if !sel.is_empty() {
                return (sel.range(), String::new(), 0);
            }

            let mut to = buffer.moved(sel.head, motion);

            if motion == Motion::Left {
                let start = buffer.line_start(buffer.line_of(sel.head));
                let head = buffer.slice(start..sel.head);

                if spaces && !head.is_empty() && head.bytes().all(|b| b == b' ') {
                    to = start + (head.len() - 1) / unit * unit;
                }

                let around = (buffer.char_before(sel.head), buffer.char_after(sel.head));

                if matches!(
                    around,
                    (Some('('), Some(')'))
                        | (Some('['), Some(']'))
                        | (Some('{'), Some('}'))
                        | (Some('"'), Some('"'))
                        | (Some('\''), Some('\''))
                        | (Some('`'), Some('`'))
                ) {
                    return (to..sel.head + 1, String::new(), 0);
                }
            }

            (to.min(sel.head)..to.max(sel.head), String::new(), 0)
        });
    }

    /// Where one motion leads from `at`.
    pub fn moved(&self, at: usize, motion: Motion) -> usize {
        match motion {
            Motion::Left => self.step(at, false),
            Motion::Right => self.step(at, true),
            Motion::WordLeft => {
                let mut to = at;
                let mut kind = None;

                for c in self.rope.byte_slice(..at).chars().rev() {
                    let k = class(c);

                    if k == 3 {
                        if to == at {
                            return self.step(at, false);
                        }

                        break;
                    }

                    if kind.is_some_and(|kind| kind != k) {
                        break;
                    }

                    if k != 0 {
                        kind = Some(k);
                    }

                    to -= c.len_utf8();
                }

                to
            }
            Motion::WordRight => {
                let mut to = at;
                let mut kind = None;

                for c in self.rope.byte_slice(at..).chars() {
                    let k = class(c);

                    if k == 3 {
                        if to == at {
                            return self.step(at, true);
                        }

                        break;
                    }

                    if kind.is_some_and(|kind| kind != k) {
                        break;
                    }

                    if k != 0 {
                        kind = Some(k);
                    }

                    to += c.len_utf8();
                }

                to
            }
            Motion::LineStart => {
                let line = self.line_of(at);
                let start = self.line_start(line);
                let end = self.line_end(line);
                let blank: usize = self
                    .rope
                    .byte_slice(start..end)
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .map(char::len_utf8)
                    .sum();

                if at == start + blank { start } else { start + blank }
            }
            Motion::LineEnd => self.line_end(self.line_of(at)),
            Motion::Start => 0,
            Motion::End => self.len(),
        }
    }

    fn step(&self, at: usize, forward: bool) -> usize {
        let line = self.line_of(at);
        let (start, end) = (self.line_start(line), self.line_end(line));

        if forward && at >= end {
            return if line + 1 < self.line_count() {
                self.line_start(line + 1)
            } else {
                self.len()
            };
        }

        if !forward && at <= start {
            return if line > 0 { self.line_end(line - 1) } else { 0 };
        }

        let row = self.rope.line(line);
        let mut cursor = GraphemeCursor::new(at - start, end - start, true);
        // Starts with the text around the caret, and reads more of the line when it is needed.
        let piece = |from: usize| {
            let to = self.boundary((start + from + 64).min(end)) - start;
            let from = self.boundary(start + from) - start;

            (from, row.byte_slice(from..to).to_string())
        };
        let (mut from, mut text) = piece((at - start).saturating_sub(32));

        loop {
            let found = if forward {
                cursor.next_boundary(&text, from)
            } else {
                cursor.prev_boundary(&text, from)
            };

            match found {
                Ok(offset) => return offset.map_or(if forward { end } else { start }, |o| start + o),
                Err(GraphemeIncomplete::NextChunk) => (from, text) = piece(from + text.len()),
                Err(GraphemeIncomplete::PrevChunk) => {
                    let (before, mut longer) = piece(from.saturating_sub(64));
                    longer.truncate(from - before);
                    (from, text) = (before, longer);
                }
                Err(GraphemeIncomplete::PreContext(until)) => {
                    let (before, mut context) = piece(until.saturating_sub(64));
                    context.truncate(until - before);
                    cursor.provide_context(&context, before);
                }
                Err(GraphemeIncomplete::InvalidOffset) => return if forward { end } else { start },
            }
        }
    }

    pub fn move_carets(&mut self, motion: Motion, extend: bool) {
        let sels = self
            .sels
            .iter()
            .map(|sel| {
                if !extend && !sel.is_empty() && matches!(motion, Motion::Left | Motion::Right) {
                    let range = sel.range();
                    return Sel::caret(if motion == Motion::Left {
                        range.start
                    } else {
                        range.end
                    });
                }

                let head = self.moved(sel.head, motion);

                if extend {
                    Sel::new(sel.anchor, head)
                } else {
                    Sel::caret(head)
                }
            })
            .collect();
        self.set_sels(sels);
    }

    pub fn word_range(&self, at: usize) -> Range<usize> {
        self.word_near(at, usize::MAX)
    }

    /// The same, but it reads at most so many letters to each side.
    pub fn word_near(&self, at: usize, most: usize) -> Range<usize> {
        let line = self.line_of(at);
        let (start, end) = (self.line_start(line), self.line_end(line));
        let at = at.min(end);
        let kind = self
            .char_after(at)
            .filter(|_| at < end)
            .map(class)
            .into_iter()
            .chain(self.char_before(at).filter(|_| at > start).map(class))
            .min_by_key(|k| match k {
                1 => 0,
                2 => 1,
                _ => 2,
            });
        let Some(kind) = kind else {
            return at..at;
        };

        let before: usize = self
            .rope
            .byte_slice(start..at)
            .chars()
            .rev()
            .take(most)
            .take_while(|c| class(*c) == kind)
            .map(char::len_utf8)
            .sum();
        let after: usize = self
            .rope
            .byte_slice(at..end)
            .chars()
            .take(most)
            .take_while(|c| class(*c) == kind)
            .map(char::len_utf8)
            .sum();

        at - before..at + after
    }

    /// The lines that a selection touches. A selection that ends at a line start leaves that line out.
    fn lines_of(&self, sel: Sel) -> Range<usize> {
        let range = sel.range();
        let first = self.line_of(range.start);
        let mut last = self.line_of(range.end);

        if last > first && self.line_start(last) == range.end {
            last -= 1;
        }

        first..last + 1
    }

    /// The touched lines of all selections, each once.
    fn touched_lines(&self) -> Vec<usize> {
        let mut lines: Vec<usize> = self.sels.iter().flat_map(|s| self.lines_of(*s)).collect();
        lines.sort_unstable();
        lines.dedup();

        lines
    }

    /// Applies edits and lets the selections move along with the text around them.
    pub fn apply_around(&mut self, edits: Vec<Edit>) {
        let map = |at: usize| {
            let mut to = at as isize;

            for edit in &edits {
                if edit.range.end <= at {
                    to += edit.text.len() as isize - edit.range.len() as isize;
                } else if edit.range.start < at {
                    to -= (at - edit.range.start) as isize;
                }
            }

            to as usize
        };
        let after = self
            .sels
            .iter()
            .map(|s| Sel::new(map(s.anchor), map(s.head)))
            .collect();
        self.apply(edits, after, false);
    }

    pub fn tab(&mut self) {
        // Also a single line that is selected with its line ending.
        let has_lines = |s: &Sel| self.line_of(s.range().start) != self.line_of(s.range().end);

        if self.sels.iter().any(has_lines) {
            let unit = self.indent.clone();
            let edits = self
                .touched_lines()
                .into_iter()
                .filter(|&line| self.line_end(line) > self.line_start(line))
                .map(|line| Edit {
                    range: self.line_start(line)..self.line_start(line),
                    text: unit.clone(),
                })
                .collect();
            self.apply_around(edits);
            return;
        }

        let unit = self.indent.clone();

        self.replace_sels(false, |buffer, sel| {
            if unit == "\t" {
                return (sel.range(), unit.clone(), 0);
            }

            let start = sel.range().start;
            let column = start - buffer.line_start(buffer.line_of(start));

            (sel.range(), " ".repeat(unit.len() - column % unit.len()), 0)
        });
    }

    pub fn outdent(&mut self) {
        let width = if self.indent == "\t" {
            self.tab_width
        } else {
            self.indent.len()
        };
        let mut text = String::new();
        let mut edits = Vec::new();

        for line in self.touched_lines() {
            self.read_line(line, &mut text);
            let spaces = text.bytes().take(width).take_while(|b| *b == b' ').count();
            let cut = if text.starts_with('\t') { 1 } else { spaces };

            if cut > 0 {
                let start = self.line_start(line);
                edits.push(Edit {
                    range: start..start + cut,
                    text: String::new(),
                });
            }
        }

        self.apply_around(edits);
    }

    pub fn toggle_comment(&mut self, lang: Lang) {
        let (open, close) = match (lang.line_comment(), lang.block_comment()) {
            (Some(prefix), _) => (prefix, ""),
            (None, Some(pair)) => pair,
            (None, None) => return,
        };
        let mut lines = Vec::new();
        let mut text = String::new();

        for line in self.touched_lines() {
            self.read_line(line, &mut text);

            if !text.trim().is_empty() {
                lines.push((line, text.clone()));
            }
        }

        let commented = lines
            .iter()
            .all(|(_, t)| t.trim().strip_prefix(open).is_some_and(|t| t.ends_with(close)));
        // The indentation that all lines share.
        let indent = |t: &str| t.len() - t.trim_start_matches([' ', '\t']).len();
        let column = lines.iter().map(|(_, t)| indent(t)).min().unwrap_or(0);
        let mut edits = Vec::new();

        for (line, text) in &lines {
            let start = self.line_start(*line);

            if commented {
                let at = text.len() - text.trim_start().len();
                let space = text[at + open.len()..].starts_with(' ') as usize;
                edits.push(Edit {
                    range: start + at..start + at + open.len() + space,
                    text: String::new(),
                });

                if !close.is_empty() {
                    let end = text.trim_end().len();
                    let inner = &text[..end - close.len()];
                    let space = (inner.ends_with(' ') && inner.len() > at + open.len() + space) as usize;
                    edits.push(Edit {
                        range: start + end - close.len() - space..start + end,
                        text: String::new(),
                    });
                }
            } else {
                edits.push(Edit {
                    range: start + column..start + column,
                    text: format!("{open} "),
                });

                if !close.is_empty() {
                    let end = start + text.trim_end().len();
                    edits.push(Edit {
                        range: end..end,
                        text: format!(" {close}"),
                    });
                }
            }
        }

        self.apply_around(edits);
    }

    /// The line ending of a line. The last line of a file has none.
    fn eol_of(&self, line: usize) -> String {
        self.slice(self.line_end(line)..self.line_start(line + 1))
    }

    /// The text of a line with a line ending, also for the last line of a file.
    fn full_line(&self, line: usize) -> String {
        let mut text = self.slice(self.line_start(line)..self.line_start(line + 1));

        if !text.ends_with('\n') {
            text.push_str(self.eol);
        }

        text
    }

    /// Duplicates the lines of the carets, and selected text. The carets go to the lower copy, or stay in
    /// the upper one.
    pub fn duplicate(&mut self, up: bool) {
        // What is inserted, and which selection moves to it. A line with several carets counts once.
        let mut copies: Vec<(usize, String)> = Vec::new();
        let mut owners = Vec::new();
        let sels = self.sorted_sels();

        for sel in &sels {
            let (at, text) = if sel.is_empty() {
                let line = self.line_of(sel.head);
                (self.line_start(line), self.full_line(line))
            } else {
                (sel.range().end, self.slice(sel.range()))
            };
            let known = copies
                .iter()
                .position(|c| sel.is_empty() && *c == (at, text.clone()));
            owners.push(known.unwrap_or(copies.len()));

            if known.is_none() {
                copies.push((at, text));
            }
        }

        let after = sels
            .iter()
            .zip(&owners)
            .map(|(sel, &owner)| {
                if up {
                    let own = copies[owner].0;
                    let above = copies.iter().filter(|c| c.0 < own);
                    let moved = above.map(|c| c.1.len()).sum::<usize>();
                    return Sel::new(sel.anchor + moved, sel.head + moved);
                }

                if sel.is_empty() {
                    let above = copies.iter().filter(|c| c.0 <= sel.head);
                    return Sel::caret(sel.head + above.map(|c| c.1.len()).sum::<usize>());
                }

                let at = copies[owner].0;
                // The order of copies at the same place is the order of the selections.
                let before: usize = copies
                    .iter()
                    .enumerate()
                    .filter(|(i, c)| (c.0, *i) < (at, owner))
                    .map(|(_, c)| c.1.len())
                    .sum();

                Sel::new(at + before, at + before + copies[owner].1.len())
            })
            .collect();
        copies.sort_by_key(|c| c.0);
        let edits = copies
            .into_iter()
            .map(|(at, text)| Edit { range: at..at, text })
            .collect();
        self.apply(edits, after, false);
    }

    /// The range that removes whole lines, for each block of lines that follow each other.
    fn line_blocks(&self, lines: &[usize]) -> Vec<Range<usize>> {
        lines
            .chunk_by(|a, b| a + 1 == *b)
            .map(|block| {
                let (first, last) = (block[0], block[block.len() - 1]);
                let mut range = self.line_start(first)..self.line_start(last + 1);

                // Without a line below, the line ending above goes.
                if last + 1 >= self.line_count() && first > 0 {
                    range.start = self.line_end(first - 1);
                }

                range
            })
            .collect()
    }

    pub fn delete_lines(&mut self) {
        let edits = self
            .line_blocks(&self.touched_lines())
            .into_iter()
            .map(|range| Edit {
                range,
                text: String::new(),
            })
            .collect();
        self.apply_around(edits);
        let sels = self.sels.iter().map(|s| Sel::caret(s.head)).collect();
        self.set_sels(sels);
    }

    /// Moves the lines of each selection. Blocks at the first or last line stay.
    pub fn move_lines(&mut self, down: bool) {
        let mut blocks: Vec<Range<usize>> = self
            .touched_lines()
            .chunk_by(|a, b| a + 1 == *b)
            .map(|block| block[0]..block[block.len() - 1] + 1)
            .collect();
        let count = self.line_count();
        blocks.retain(|b| if down { b.end < count } else { b.start > 0 });

        if blocks.is_empty() {
            return;
        }

        let mut after = self.sels.clone();
        let mut edits = Vec::new();

        for lines in blocks {
            let (edit, moved) = self.moved_block(&lines, down);
            let block = self.line_start(lines.start);
            let end = edit.range.end;
            // The text keeps its length, so nothing else moves.
            let place = |at: usize| (edit.range.start + moved + (at - block)).min(end);

            for (sel, new) in self.sels.iter().zip(&mut after) {
                if lines.contains(&self.lines_of(*sel).start) {
                    *new = Sel::new(place(sel.anchor), place(sel.head));
                }
            }

            edits.push(edit);
        }

        self.apply(edits, after, false);
    }

    /// The block and the line next to it change places. Returns the edit, and where the block starts
    /// in its text.
    fn moved_block(&self, lines: &Range<usize>, down: bool) -> (Edit, usize) {
        let (top, bottom) = if down {
            (lines.start, lines.end)
        } else {
            (lines.start - 1, lines.end - 1)
        };
        let mut order: Vec<usize> = (top..=bottom).collect();

        if down {
            order.rotate_right(1);
        } else {
            order.rotate_left(1);
        }

        let mut endings: Vec<String> = order.iter().map(|line| self.eol_of(*line)).collect();

        // Every line ending moves with its line, but the file still ends without one.
        if let Some(at) = endings.iter().position(String::is_empty) {
            let count = endings.len();
            endings.swap(at, count - 1);
        }

        let mut text = String::new();
        let mut moved = 0;

        for (line, ending) in order.iter().zip(&endings) {
            if *line == lines.start {
                moved = text.len();
            }

            text.push_str(&self.slice(self.line_start(*line)..self.line_end(*line)));
            text.push_str(ending);
        }

        let range = self.line_start(top)..self.line_start(bottom + 1);

        (Edit { range, text }, moved)
    }

    /// The first call selects the word, the next ones add the next place with the same text.
    pub fn select_next_occurrence(&mut self) {
        let primary = self.primary();

        if primary.is_empty() {
            let range = self.word_range(primary.head);
            let mut sels = self.sels.clone();
            *sels.last_mut().unwrap() = Sel::new(range.start, range.end);
            self.set_sels(sels);
            return;
        }

        let needle = self.slice(primary.range());
        let text = self.text();
        let from = primary.range().end;
        let taken = |at: usize| {
            let overlaps = |s: &Sel| s.range().start < at + needle.len() && at < s.range().end;
            self.sels.iter().any(overlaps)
        };
        let found = memchr::memmem::find_iter(&text.as_bytes()[from..], needle.as_bytes())
            .map(|at| at + from)
            .chain(memchr::memmem::find_iter(text.as_bytes(), needle.as_bytes()))
            .find(|at| !taken(*at));

        if let Some(at) = found {
            let mut sels = self.sels.clone();
            sels.push(Sel::new(at, at + needle.len()));
            self.set_sels(sels);
        }
    }

    /// Selects every place with the text of the selection, or with the word at the caret. False when
    /// there are more than `MAX_CARETS`.
    pub fn select_all_occurrences(&mut self) -> bool {
        if self.primary().is_empty() {
            self.select_next_occurrence();
        }

        let own = self.primary().range();

        if own.is_empty() {
            return true;
        }

        let text = self.text();
        let needle = &text.as_bytes()[own.clone()];
        let places = |part: Range<usize>| {
            memchr::memmem::find_iter(&text.as_bytes()[part.clone()], needle)
                .map(move |at| Sel::new(part.start + at, part.start + at + needle.len()))
        };
        // Around the selection, which stays: a place that overlaps it is another one.
        let mut sels: Vec<Sel> = places(0..own.start)
            .chain(places(own.end..text.len()))
            .take(MAX_CARETS)
            .collect();
        let is_all = sels.len() < MAX_CARETS;
        sels.truncate(MAX_CARETS - 1);
        sels.push(Sel::new(own.start, own.end));
        self.set_sels(sels);

        is_all
    }

    /// Selects whole lines; the next call adds the line below.
    pub fn select_lines(&mut self) {
        let sels = self
            .sels
            .iter()
            .map(|sel| {
                let range = sel.range();
                let start = self.line_start(self.line_of(range.start));

                Sel::new(start, self.line_start(self.line_of(range.end) + 1))
            })
            .collect();
        self.set_sels(sels);
    }

    pub fn insert_line_below(&mut self) {
        let before = self.sels.clone();
        self.move_carets(Motion::LineEnd, false);
        self.newline();
        self.undo_selects(before);
    }

    pub fn insert_line_above(&mut self) {
        let eol = self.eol;
        let before = self.sels.clone();
        let start = |sel: &Sel| Sel::caret(self.line_start(self.line_of(sel.head)));
        // Two carets in one line become one.
        self.set_sels(self.sels.iter().map(start).collect());

        self.replace_sels(false, |buffer, sel| {
            let text = format!("{}{eol}", buffer.indent_of(buffer.line_of(sel.head)));

            (sel.range(), text, eol.len())
        });
        self.undo_selects(before);
    }

    /// Undo of the last step goes back to these selections: the carets moved before the change.
    fn undo_selects(&mut self, sels: Vec<Sel>) {
        if let Some(last) = self.undo.last_mut() {
            last.before = sels;
        }
    }

    /// The spaces and tabs at the start of a line.
    fn indent_of(&self, line: usize) -> String {
        self.rope
            .byte_slice(self.line_start(line)..self.line_end(line))
            .chars()
            .take_while(|c| matches!(c, ' ' | '\t'))
            .collect()
    }

    /// Puts the lines of each selection on one line. A caret takes the line below.
    pub fn join_lines(&mut self) {
        let mut lines: Vec<usize> = self
            .sels
            .iter()
            .flat_map(|sel| {
                let lines = self.lines_of(*sel);
                lines.start..(lines.end - 1).max(lines.start + 1)
            })
            .filter(|line| line + 1 < self.line_count())
            .collect();
        lines.sort_unstable();
        lines.dedup();
        let edits = lines
            .into_iter()
            .map(|line| {
                let end = self.line_end(line);
                let next = self.line_start(line + 1) + self.indent_of(line + 1).len();
                let no_gap = next == self.line_end(line + 1)
                    || end == self.line_start(line)
                    || self.char_before(end).is_some_and(char::is_whitespace);

                Edit {
                    range: end..next,
                    text: if no_gap { "" } else { " " }.to_owned(),
                }
            })
            .collect();
        self.apply_around(edits);
    }

    /// Changes the text of each selection, which stays selected. A caret stands for its word.
    pub fn change_text(&mut self, change: impl Fn(&str) -> String) {
        let mut ranges: Vec<Range<usize>> = self
            .sels
            .iter()
            .map(|sel| {
                if sel.is_empty() {
                    self.word_range(sel.head)
                } else {
                    sel.range()
                }
            })
            .collect();
        // The word around a caret can start before a selection in it.
        ranges.sort_by_key(|range| range.start);
        self.rewrite(ranges, change);
    }

    /// Sorts the lines of each selection, or all lines when nothing is selected.
    pub fn sort_lines(&mut self) {
        let mut ranges: Vec<Range<usize>> = self
            .sorted_sels()
            .into_iter()
            .filter(|sel| !sel.is_empty())
            .map(|sel| self.lines_of(sel))
            .map(|lines| self.line_start(lines.start)..self.line_end(lines.end - 1))
            .collect();

        if ranges.is_empty() {
            let mut last = self.line_count() - 1;

            // The empty line at the end of a file stays there.
            if last > 0 && self.line_end(last) == self.line_start(last) {
                last -= 1;
            }

            ranges.push(0..self.line_end(last));
        }

        self.rewrite(ranges, |text| {
            let (mut lines, mut ends) = (Vec::new(), Vec::new());

            for line in text.split('\n') {
                let bare = line.strip_suffix('\r').unwrap_or(line);
                lines.push(bare);
                ends.push(&line[bare.len()..]);
            }

            lines.sort_by_cached_key(|line| line.to_lowercase());
            // The line endings stay where they are: a file can have both kinds.
            let lines: Vec<String> = lines
                .iter()
                .zip(ends)
                .map(|(l, end)| format!("{l}{end}"))
                .collect();

            lines.join("\n")
        });
    }

    /// Replaces ranges, which must be sorted, with a change of their text, and selects the result.
    fn rewrite(&mut self, mut ranges: Vec<Range<usize>>, change: impl Fn(&str) -> String) {
        // Two selections in one line, or two carets in one word.
        ranges.dedup_by(|next, last| {
            let overlaps = next.start < last.end;

            if overlaps {
                last.end = last.end.max(next.end);
            }

            overlaps
        });

        let mut edits: Vec<Edit> = Vec::new();
        let mut after = Vec::new();
        let mut shift = 0isize;

        for range in ranges {
            let text = change(&self.slice(range.clone()));
            let start = (range.start as isize + shift) as usize;
            after.push(Sel::new(start, start + text.len()));
            shift += text.len() as isize - range.len() as isize;
            edits.push(Edit { range, text });
        }

        self.apply(edits, after, false);
    }

    pub fn trim_trailing_spaces(&mut self) {
        let mut text = String::new();
        let mut edits = Vec::new();

        for line in 0..self.line_count() {
            self.read_line(line, &mut text);
            let kept = text.trim_end_matches([' ', '\t']).len();

            if kept < text.len() {
                let start = self.line_start(line);
                edits.push(Edit {
                    range: start + kept..start + text.len(),
                    text: String::new(),
                });
            }
        }

        self.apply_around(edits);
    }

    /// Moves each caret from a bracket to the other one of its pair.
    pub fn go_to_bracket(&mut self) {
        let sels = self
            .sels
            .iter()
            .map(|sel| match self.matching_bracket(sel.head) {
                // The bracket behind the caret counts first: in `()` it may be next to both.
                Some((open, close)) if sel.head == open || (sel.head == open + 1 && sel.head != close) => {
                    Sel::caret(close)
                }
                Some((open, _)) => Sel::caret(open),
                None => *sel,
            })
            .collect();
        self.set_sels(sels);
    }

    /// Changes all line endings.
    pub fn set_eol(&mut self, eol: &'static str) {
        let format = Format { eol, ..self.format() };
        self.convert(format, |text| text.replace("\r\n", "\n").replace('\n', eol));
    }

    /// Changes the indentation of all lines from tabs to spaces or back.
    pub fn set_indent(&mut self, indent: &str) {
        let old = if self.indent == "\t" {
            self.tab_width
        } else {
            self.indent.len()
        };
        let format = Format {
            indent: indent.to_owned(),
            ..self.format()
        };
        self.convert(format, |text| {
            let mut out = String::with_capacity(text.len());

            for line in text.split_inclusive('\n') {
                let blank = line.len() - line.trim_start_matches([' ', '\t']).len();
                let columns = line[..blank]
                    .bytes()
                    .fold(0, |n, b| if b == b'\t' { (n / old + 1) * old } else { n + 1 });
                out.push_str(&indent.repeat(columns / old));
                out.push_str(&" ".repeat(columns % old));
                out.push_str(&line[blank..]);
            }

            out
        });
    }

    /// Changes the whole text and keeps the caret where it was.
    fn convert(&mut self, format: Format, change: impl Fn(&str) -> String) {
        let old = self.text();
        let new = change(&old);

        if old == new {
            self.swap_format(format);
            return;
        }

        let caret = change(&old[..self.primary().head]).len().min(new.len());
        let edit = Edit {
            range: 0..old.len(),
            text: new,
        };
        self.apply_with(vec![edit], vec![Sel::caret(caret)], false, Some(format));
    }

    /// The file is written in this encoding from now on. This is a step that undo takes back.
    pub fn set_encoding(&mut self, encoding: &'static Encoding, bom: bool) {
        let format = Format {
            encoding,
            bom,
            ..self.format()
        };

        if format != self.format() {
            self.apply_with(Vec::new(), self.sels.clone(), false, Some(format));
        }
    }

    /// The text for the clipboard. Without a selection it is the whole line.
    pub fn copy_text(&self) -> String {
        let mut text = String::new();
        let mut last = None;
        let sels = self.sorted_sels();

        for sel in &sels {
            if sel.is_empty() {
                let line = self.line_of(sel.head);

                if last.replace(line) != Some(line) {
                    text.push_str(&self.full_line(line));
                }
            } else {
                text.push_str(&self.slice(sel.range()));

                if sels.len() > 1 {
                    text.push_str(self.eol);
                }
            }
        }

        if sels.len() > 1 && sels.last().is_some_and(|s| !s.is_empty()) {
            text.truncate(text.len() - self.eol.len());
        }

        text
    }

    /// Removes what `copy_text` returns.
    pub fn cut(&mut self) {
        let mut lines: Vec<usize> = self
            .sels
            .iter()
            .filter(|s| s.is_empty())
            .map(|s| self.line_of(s.head))
            .collect();
        lines.sort_unstable();
        lines.dedup();
        let mut ranges = self.line_blocks(&lines);
        ranges.extend(self.sels.iter().filter(|s| !s.is_empty()).map(Sel::range));
        ranges.sort_by_key(|r| r.start);
        let mut edits: Vec<Edit> = Vec::new();

        for range in ranges {
            match edits.last_mut() {
                Some(last) if range.start < last.range.end => {
                    last.range.end = last.range.end.max(range.end);
                }
                _ => edits.push(Edit {
                    range,
                    text: String::new(),
                }),
            }
        }

        self.apply_around(edits);
        let sels = self.sels.iter().map(|s| Sel::caret(s.head)).collect();
        self.set_sels(sels);
    }

    /// The other bracket of the pair next to `at`. It looks at most 200 KB far.
    pub fn matching_bracket(&self, at: usize) -> Option<(usize, usize)> {
        const LIMIT: usize = 200_000;
        const PAIRS: [(u8, u8); 3] = [(b'(', b')'), (b'[', b']'), (b'{', b'}')];

        for from in [Some(at).filter(|a| *a < self.len()), at.checked_sub(1)]
            .into_iter()
            .flatten()
        {
            let byte = self.rope.byte(from);

            for (open, close) in PAIRS {
                let mut depth = 0i32;

                if byte == open {
                    for (i, b) in self.rope.byte_slice(from..).bytes().take(LIMIT).enumerate() {
                        depth += (b == open) as i32 - (b == close) as i32;

                        if depth == 0 {
                            return Some((from, from + i));
                        }
                    }
                } else if byte == close {
                    for (i, b) in self
                        .rope
                        .byte_slice(..from + 1)
                        .bytes()
                        .rev()
                        .take(LIMIT)
                        .enumerate()
                    {
                        depth += (b == close) as i32 - (b == open) as i32;

                        if depth == 0 {
                            return Some((from - i, from));
                        }
                    }
                }
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(text: &str) -> Buffer {
        let mut buffer = Buffer::new(text, Lang::JavaScript);

        // Windows has another line end for a text without one.
        if !text.contains('\n') {
            buffer.eol = "\n";
        }

        buffer
    }

    fn with(text: &str, sels: &[(usize, usize)]) -> Buffer {
        let mut buffer = Buffer::new(text, Lang::Plain);
        buffer.eol = "\n";
        buffer.set_sels(sels.iter().map(|s| Sel::new(s.0, s.1)).collect());
        buffer
    }

    fn ranges(buffer: &Buffer) -> Vec<Range<usize>> {
        buffer.sorted_sels().iter().map(Sel::range).collect()
    }

    #[test]
    fn typing_a_word_is_one_change() {
        let mut b = with("a b", &[(1, 1)]);

        for c in ["x", "y", "z"] {
            b.type_text(c);
        }

        assert_eq!((b.undo.len(), b.undo[0].changes.len()), (1, 1));
        b.undo();
        assert_eq!(b.text(), "a b");
        b.redo();
        assert_eq!(b.text(), "axyz b");

        let mut b = with("a b", &[(1, 1), (3, 3)]);
        b.type_text("x");
        b.type_text("y");
        assert_eq!(b.text(), "axy bxy");
        b.undo();
        assert_eq!(b.text(), "a b");
    }

    #[test]
    fn moves_lines_when_the_last_caret_is_above_the_others() {
        let mut b = with("a\nb\nc\nd\ne\n", &[(6, 6), (2, 2)]);
        b.move_lines(false);
        assert_eq!(b.text(), "b\na\nd\nc\ne\n");
        b.move_lines(true);
        assert_eq!(b.text(), "a\nb\nc\nd\ne\n");
    }

    #[test]
    fn selects_all_occurrences_and_lines() {
        let mut b = with("ab cab\nab", &[(1, 1)]);
        b.select_all_occurrences();
        assert_eq!(ranges(&b), [0..2, 4..6, 7..9]);
        assert_eq!(b.primary().range(), 0..2);

        // A place that overlaps the selection is left out.
        let mut b = with("aaa aaaa", &[(1, 3)]);
        assert!(b.select_all_occurrences());
        assert_eq!(ranges(&b), [1..3, 4..6, 6..8]);
        let mut b = with(&"a ".repeat(MAX_CARETS), &[(0, 1)]);
        assert!(b.select_all_occurrences());
        assert_eq!(b.sels().len(), MAX_CARETS);
        let mut b = with(&"a ".repeat(MAX_CARETS + 1), &[(0, 1)]);
        assert!(!b.select_all_occurrences());
        assert_eq!((b.sels().len(), b.primary().range()), (MAX_CARETS, 0..1));

        let mut b = with("ab\ncd\nef", &[(4, 4)]);
        b.select_lines();
        assert_eq!(ranges(&b), vec![3..6]);
        b.select_lines();
        assert_eq!(ranges(&b), vec![3..8]);
    }

    #[test]
    fn inserts_and_joins_lines() {
        let mut b = with("  ab\nc", &[(3, 3)]);
        b.insert_line_below();
        assert_eq!((b.text().as_str(), b.primary().head), ("  ab\n  \nc", 7));
        let mut b = with("a\n  bc", &[(5, 5)]);
        b.insert_line_above();
        assert_eq!((b.text().as_str(), b.primary().head), ("a\n  \n  bc", 4));

        let mut b = with("a\n  b\n\nc \nd\ne", &[(0, 12)]);
        b.join_lines();
        assert_eq!(b.text(), "a bc d\ne");
        let mut b = with("a\nb\nc", &[(0, 0)]);
        b.join_lines();
        assert_eq!(b.text(), "a b\nc");
        let mut b = with("a", &[(0, 0)]);
        b.join_lines();
        assert_eq!(b.text(), "a");
    }

    #[test]
    fn changes_text_and_keeps_it_selected() {
        let mut b = with("stra\u{df}e ab", &[(1, 1), (2, 2), (8, 10)]);
        b.change_text(str::to_uppercase);
        assert_eq!(b.text(), "STRASSE AB");
        assert_eq!(ranges(&b), [0..7, 8..10]);

        let mut b = with("c\nB\na\nz", &[(0, 5)]);
        b.sort_lines();
        assert_eq!(b.text(), "a\nB\nc\nz");
        let mut b = with("c\nb\na\n", &[(0, 0)]);
        b.sort_lines();
        assert_eq!(b.text(), "a\nb\nc\n");

        for (text, sorted) in [
            ("b\na\n\n", "\na\nb\n"),
            ("c\n\nb\r\na", "\na\nb\r\nc"),
            ("\n\n", "\n\n"),
        ] {
            let mut b = with(text, &[(0, 0)]);
            b.sort_lines();
            assert_eq!(b.text(), sorted);
        }

        // Both selections touch the line `c`.
        let mut b = with("d\nccc\nb\na", &[(0, 3), (4, 7)]);
        b.sort_lines();
        assert_eq!(b.text(), "b\nccc\nd\na");
        let mut b = with("abc def", &[(1, 1), (2, 6)]);
        b.change_text(str::to_uppercase);
        assert_eq!(b.text(), "ABC DEf");

        let mut b = with("a \n\t\nb\t c", &[(3, 3)]);
        b.trim_trailing_spaces();
        assert_eq!((b.text().as_str(), b.primary().head), ("a\n\nb\t c", 2));
    }

    #[test]
    fn goes_to_the_other_bracket() {
        let mut b = with("f(a[1])", &[(1, 1)]);
        b.go_to_bracket();
        assert_eq!(b.primary().head, 6);
        b.go_to_bracket();
        assert_eq!(b.primary().head, 1);

        let mut b = with("x()[]", &[(2, 2)]);

        for head in [1, 2, 1] {
            b.go_to_bracket();
            assert_eq!(b.primary().head, head);
        }

        b.set_caret(5);
        b.go_to_bracket();
        assert_eq!(b.primary().head, 3);
    }

    fn edit(range: Range<usize>, text: &str) -> Edit {
        Edit {
            range,
            text: text.into(),
        }
    }

    #[test]
    fn the_scope_moves_with_the_text() {
        let mut b = with("a\na\na\n", &[(0, 0)]);
        b.scope = Some(0..4);
        b.apply_around(vec![edit(0..1, "aaa"), edit(2..3, "aaa")]);
        assert_eq!(b.scope, Some(0..8));
        b.undo();
        assert_eq!(b.scope, Some(0..4));
        b.redo();
        assert_eq!(b.scope, Some(0..8));

        for (range, text, scope) in [
            (0..0, "xx", 5..8),
            (0..2, "", 1..4),
            (2..4, "xyz", 5..7),
            (5..7, "xyz", 3..5),
            (6..6, "new", 3..6),
            (3..3, "new", 3..9),
            (0..8, "xyz", 3..3),
            (3..6, "", 3..3),
        ] {
            let mut b = with("12345678", &[(0, 0)]);
            b.scope = Some(3..6);
            b.apply_around(vec![edit(range.clone(), text)]);
            assert_eq!(b.scope, Some(scope), "{range:?}");
        }
    }

    #[test]
    fn undo_brings_the_scope_back() {
        // Text at the end of the scope, the whole scope, and all line endings.
        let changes: [fn(&mut Buffer); 3] = [
            |b| b.apply_around(vec![edit(2..3, "")]),
            |b| b.apply_around(vec![edit(0..5, "")]),
            |b| b.set_eol("\r\n"),
        ];

        for change in changes {
            let mut b = with("a\na\na\n", &[(0, 0)]);
            b.scope = Some(0..3);
            change(&mut b);
            let after = b.scope.clone();
            b.undo();
            assert_eq!(b.scope, Some(0..3));
            b.redo();
            assert_eq!(b.scope, after);
            // A new scope stays what the user chose.
            b.scope = Some(1..2);
            b.undo();
            assert_ne!(b.scope, Some(0..3));
        }
    }

    #[test]
    fn a_save_never_changes_a_character_without_a_word() {
        for text in ["\u{a5}", "\u{203e}", "\u{1f600}"] {
            let mut b = buffer(text);
            b.encoding = encoding_rs::SHIFT_JIS;
            assert!(!b.fits_encoding(), "{text}");
        }

        let mut b = buffer("\u{65e5}\u{672c} \\ ~");
        b.encoding = encoding_rs::SHIFT_JIS;
        assert!(b.fits_encoding());
    }

    #[test]
    fn commands_work_once_for_each_line_and_word() {
        let mut b = with("  ab\nc", &[(3, 3), (4, 4)]);
        b.insert_line_above();
        assert_eq!(b.text(), "  \n  ab\nc");
        b.undo();
        assert_eq!(b.sels().len(), 2);
        b.insert_line_below();
        assert_eq!(b.text(), "  ab\n  \nc");
        b.undo();
        assert_eq!(b.sels().len(), 2);

        // The word around the second caret starts before the selection.
        let mut b = with("abcdef", &[(1, 3), (5, 5)]);
        b.change_text(str::to_uppercase);
        assert_eq!(b.text(), "ABCDEF");
    }

    #[test]
    fn undo_brings_the_format_back() {
        let mut b = with("a\r\n  b", &[(0, 0)]);
        b.eol = "\r\n";
        b.indent = "  ".into();
        b.set_eol("\n");
        b.set_indent("\t");
        b.undo();
        b.undo();
        assert_eq!((b.eol, b.indent.as_str(), b.is_dirty()), ("\r\n", "  ", false));
        b.set_caret(1);
        b.newline();
        assert_eq!(b.text(), "a\r\n\r\n  b");
        b.undo();
        b.set_eol("\n");
        b.undo();
        b.redo();
        assert_eq!((b.eol, b.text().as_str()), ("\n", "a\n  b"));

        let mut b = with("\u{e9}", &[(0, 0)]);
        b.set_encoding(UTF_8, false);
        assert!(!b.is_dirty());
        b.set_encoding(UTF_8, true);
        assert!(b.is_dirty());
        b.undo();
        assert_eq!((b.bom, b.is_dirty()), (false, false));
        // Read again with another encoding: undo brings the old text and its encoding.
        b.reload("\u{41}", WINDOWS_1252, false);
        assert!(!b.is_dirty());
        b.undo();
        assert_eq!(
            (b.encode().unwrap(), b.is_dirty()),
            ("\u{e9}".as_bytes().to_vec(), true)
        );
    }

    #[test]
    fn reads_again_only_what_a_save_would_keep() {
        use encoding_rs::{SHIFT_JIS, WINDOWS_1251};
        let bytes = b"\xEF\xBB\xBF\xC3\xA9";
        assert_eq!(decode_as(bytes, UTF_8), Some(("\u{e9}".into(), true)));
        assert_eq!(decode_as(b"\xC3\xA9", UTF_8), Some(("\u{e9}".into(), false)));
        assert_eq!(decode_as(b"caf\xE9", UTF_8), None);
        assert_eq!(
            decode_as(b"\xCF\xF0", WINDOWS_1251),
            Some(("\u{41f}\u{440}".into(), false))
        );
        assert_eq!(
            decode_as(b"\x82\xA0", SHIFT_JIS),
            Some(("\u{3042}".into(), false))
        );
        assert_eq!(decode_as(b"\x82", SHIFT_JIS), None);

        for encoding in [WINDOWS_1251, WINDOWS_1252] {
            let (text, bom) = decode_as(bytes, encoding).unwrap();
            let mut b = buffer("");
            b.reload(&text, encoding, bom);
            assert_eq!(b.encode().unwrap(), bytes);
        }
    }

    #[test]
    fn converts_the_whole_file() {
        let mut b = with("a\nb\r\ncd", &[(6, 6)]);
        b.set_eol("\r\n");
        assert_eq!((b.text().as_str(), b.primary().head), ("a\r\nb\r\ncd", 7));
        b.undo();
        assert_eq!(b.text(), "a\nb\r\ncd");

        let mut b = with("a\n    b\n      c", &[(6, 6)]);
        b.indent = "    ".into();
        b.set_indent("\t");
        assert_eq!((b.text().as_str(), b.primary().head), ("a\n\tb\n\t  c", 3));
        b.set_indent("  ");
        assert_eq!(b.text(), "a\n  b\n    c");

        let mut b = with("\u{e9}", &[(0, 0)]);
        b.mark_saved();
        b.set_encoding(WINDOWS_1252, false);
        assert!(b.is_dirty());
        assert_eq!(b.encode().unwrap(), [0xe9]);
        b.mark_saved();
        assert!(!b.is_dirty());
    }

    #[test]
    fn undo_restores_the_text_and_the_selections() {
        let mut b = buffer("one two\none\n");
        b.set_sels(vec![Sel::new(0, 3), Sel::new(8, 11)]);
        b.type_text("x");
        assert_eq!(b.text(), "x two\nx\n");
        assert!(b.is_dirty());
        assert_eq!(b.sels(), &[Sel::caret(1), Sel::caret(7)]);

        b.undo();
        assert_eq!(b.text(), "one two\none\n");
        assert_eq!(b.sels(), &[Sel::new(0, 3), Sel::new(8, 11)]);
        assert!(!b.is_dirty());

        b.redo();
        assert_eq!(b.text(), "x two\nx\n");
    }

    #[test]
    fn typing_is_one_undo_step_but_never_joins_a_saved_state() {
        let mut b = buffer("");
        b.type_text("a");
        b.type_text("b");
        b.mark_saved();
        b.type_text("c");
        b.type_text("d");
        b.undo();
        assert_eq!(b.text(), "ab");
        assert!(!b.is_dirty());
        b.undo();
        assert_eq!(b.text(), "");
        assert!(b.is_dirty());
    }

    #[test]
    fn brackets_close_and_are_typed_over() {
        let mut b = buffer("");
        b.type_text("(");
        b.type_text("\"");
        assert_eq!(b.text(), "(\"\")");
        b.type_text("\"");
        b.type_text(")");
        assert_eq!((b.text().as_str(), b.primary().head), ("(\"\")", 4));

        let mut b = buffer("don");
        b.set_caret(3);
        b.type_text("'");
        assert_eq!(b.text(), "don'");
    }

    #[test]
    fn newline_keeps_the_indentation_and_the_line_ending() {
        let mut b = buffer("  if (a) {}\r\n");
        b.set_caret(10);
        b.newline();
        assert_eq!(b.text(), "  if (a) {\r\n    \r\n  }\r\n");
        assert_eq!(b.primary().head, 16);
    }

    #[test]
    fn the_caret_treats_crlf_and_emoji_as_one_character() {
        let b = buffer("a\r\n👩‍👩‍👧b");
        assert_eq!(b.moved(1, Motion::Right), 3);
        assert_eq!(b.moved(3, Motion::Left), 1);
        let family = "👩‍👩‍👧".len();
        assert_eq!(b.moved(3, Motion::Right), 3 + family);
        assert_eq!(b.moved(3 + family, Motion::Left), 3);
    }

    #[test]
    fn lines_can_be_moved_duplicated_and_deleted() {
        let mut b = buffer("a\nbb\nccc");
        b.set_caret(2);
        b.move_lines(true);
        assert_eq!((b.text().as_str(), b.primary().head), ("a\nccc\nbb", 6));
        b.move_lines(false);
        assert_eq!((b.text().as_str(), b.primary().head), ("a\nbb\nccc", 2));
        b.duplicate(false);
        assert_eq!(b.text(), "a\nbb\nbb\nccc");
        b.set_caret(b.len());
        b.delete_lines();
        assert_eq!(b.text(), "a\nbb\nbb");
        b.set_sels(vec![Sel::new(0, b.len())]);
        b.delete_lines();
        assert_eq!(b.text(), "");
    }

    #[test]
    fn indent_and_outdent_change_every_selected_line() {
        let mut b = buffer("a\n\nb\n");
        b.set_sels(vec![Sel::new(0, 4)]);
        b.tab();
        assert_eq!(b.text(), "    a\n\n    b\n");
        b.outdent();
        assert_eq!(b.text(), "a\n\nb\n");
    }

    #[test]
    fn select_next_occurrence_adds_carets() {
        let mut b = buffer("foo bar foo foo");
        b.set_caret(1);
        b.select_next_occurrence();
        b.select_next_occurrence();
        b.select_next_occurrence();
        b.type_text("x");
        assert_eq!(b.text(), "x bar x x");
    }

    #[test]
    fn line_numbers_count_the_empty_last_line() {
        let b = buffer("a\nb\n");
        assert_eq!(b.line_count(), 3);
        assert_eq!((b.line_start(2), b.line_end(2), b.line_of(4)), (4, 4, 2));
        assert_eq!(buffer("").line_count(), 1);
    }

    #[test]
    fn a_save_keeps_the_encoding() {
        for bytes in [
            &b"\xEF\xBB\xBFhi\r\n"[..],
            &b"caf\xE9\n\x81"[..],
            &b"\xFF\xFEh\0i\0"[..],
            &b"\xFE\xFF\0h\0i"[..],
            "mixed\r\nendings\n".as_bytes(),
        ] {
            let (b, _) = Buffer::from_bytes(bytes, Path::new("a.txt")).unwrap();
            assert_eq!(b.encode().unwrap(), bytes);
        }

        assert!(Buffer::from_bytes(b"PK\x03\x04\0\0", Path::new("a.txt")).is_none());
    }

    #[test]
    fn text_that_does_not_fit_the_encoding_is_not_saved() {
        let (mut b, _) = Buffer::from_bytes(b"caf\xE9", Path::new("a.txt")).unwrap();
        b.set_caret(b.len());
        b.insert("日");
        assert!(!b.fits_encoding());
        assert!(
            b.save(Path::new("not-written"), Expect::Version(None), false)
                .is_err()
        );
        b.encoding = UTF_8;
        assert_eq!(b.encode().unwrap(), "café日".as_bytes());
    }

    #[test]
    fn reload_changes_only_the_middle_and_counts_as_saved() {
        let mut b = buffer("aaa é bbb");
        b.set_caret(1);
        b.reload("aaa è bbb", UTF_8, false);
        assert_eq!(
            (b.text().as_str(), b.is_dirty(), b.primary().head),
            ("aaa è bbb", false, 1)
        );
        b.undo();
        assert_eq!((b.text().as_str(), b.is_dirty()), ("aaa é bbb", true));
    }

    #[test]
    fn line_changes_describe_every_splice() {
        let mut b = buffer("a\nb\nc\n");
        b.set_sels(vec![Sel::new(0, 4)]);
        b.insert("x\ny\nz\n");
        assert_eq!(
            b.line_changes,
            vec![LineChange {
                line: 0,
                removed: 3,
                inserted: 4
            }]
        );
    }

    #[test]
    fn brackets_find_their_partner() {
        let b = buffer("f(a[1], (b))");
        assert_eq!(b.matching_bracket(1), Some((1, 11)));
        assert_eq!(b.matching_bracket(12), Some((1, 11)));
        assert_eq!(b.matching_bracket(0), None);
    }

    fn after(text: &str, sels: &[(usize, usize)], f: impl Fn(&mut Buffer)) -> (String, Vec<(usize, usize)>) {
        let mut b = buffer(text);
        b.set_sels(sels.iter().map(|s| Sel::new(s.0, s.1)).collect());
        f(&mut b);
        let sels = b.sels().iter().map(|s| (s.anchor, s.head)).collect();
        let text = b.text();
        b.undo();
        assert_ne!(b.text(), text, "the command changed nothing");

        (text, sels)
    }

    #[test]
    fn tab_indents_a_line_that_is_selected_with_its_ending() {
        assert_eq!(after("abc\nd", &[(0, 4)], Buffer::tab).0, "    abc\nd");
        assert_eq!(after("abc\n", &[(0, 4)], Buffer::tab).0, "    abc\n");
        assert_eq!(after("abc", &[(0, 3)], Buffer::tab).0, "    ");
    }

    #[test]
    fn comments_work_with_odd_spaces_and_short_delimiters() {
        let toggle = |text: &str, lang| after(text, &[(0, text.len())], |b| b.toggle_comment(lang)).0;
        assert_eq!(toggle(" a\n\u{3000}b", Lang::Rust), "//  a\n// \u{3000}b");
        assert_eq!(toggle("/*/", Lang::Css), "/* /*/ */");
        assert_eq!(toggle("/**/", Lang::Css), "");
        assert_eq!(toggle("  /* a */", Lang::Css), "  a");
    }

    #[test]
    fn duplicate_works_with_every_mix_of_carets() {
        let duplicate = |text: &str, sels: &[(usize, usize)]| after(text, sels, |b| b.duplicate(false));
        // A selection and a caret behind it on the same line.
        let (text, sels) = duplicate("abcd\n", &[(0, 1), (3, 3)]);
        assert_eq!(text, "abcd\naabcd\n");
        assert_eq!(sels, [(6, 7), (9, 9)]);
        // Two carets on one line.
        let (text, sels) = duplicate("abc", &[(0, 0), (2, 2)]);
        assert_eq!((text.as_str(), sels), ("abc\nabc", vec![(4, 4), (6, 6)]));
        let up = |text: &str, sels: &[(usize, usize)]| after(text, sels, |b| b.duplicate(true));
        assert_eq!(up("a\nbc", &[(3, 3)]), ("a\nbc\nbc".into(), vec![(3, 3)]));
        assert_eq!(up("abc", &[(0, 1)]), ("aabc".into(), vec![(0, 1)]));
    }

    #[test]
    fn cut_removes_exactly_what_it_copies() {
        let cut = |text: &str, sels: &[(usize, usize)]| {
            let mut b = buffer(text);
            b.set_sels(sels.iter().map(|s| Sel::new(s.0, s.1)).collect());
            let copied = b.copy_text();
            b.cut();

            (copied, b.text())
        };
        let text = "one\ntwo\nthree";
        assert_eq!(
            cut(text, &[(0, 0), (4, 4)]),
            ("one\ntwo\n".into(), "three".into())
        );
        assert_eq!(
            cut(text, &[(0, 1), (5, 5)]),
            ("o\ntwo\n".into(), "ne\nthree".into())
        );
        assert_eq!(
            cut(text, &[(5, 5), (8, 9)]),
            ("two\nt".into(), "one\nhree".into())
        );
        assert_eq!(cut(text, &[(9, 9)]), ("three\n".into(), "one\ntwo".into()));
        assert_eq!(
            cut(text, &[(4, 5), (6, 6)]),
            ("t\ntwo\n".into(), "one\nthree".into())
        );
    }

    #[test]
    fn select_next_occurrence_never_overlaps() {
        let mut b = buffer("aaa");
        b.set_sels(vec![Sel::new(1, 3)]);
        b.select_next_occurrence();
        assert_eq!(b.sels(), [Sel::new(1, 3)]);
    }

    #[test]
    fn lines_keep_their_own_endings() {
        let up = |text: &str, sel| after(text, &[sel], |b| b.move_lines(false));
        let down = |text: &str, sel| after(text, &[sel], |b| b.move_lines(true));
        assert_eq!(down("a\r\nb\nc\n", (0, 0)), ("b\na\r\nc\n".into(), vec![(2, 2)]));
        assert_eq!(up("a\r\nb\nc", (5, 5)), ("a\r\nc\nb".into(), vec![(3, 3)]));
        assert_eq!(up("a\r\nb\nc", (3, 6)), ("b\nc\r\na".into(), vec![(0, 3)]));
        let delete = |text: &str, sel| after(text, &[sel], Buffer::delete_lines).0;
        assert_eq!(delete("a\nb\nc", (2, 5)), "a");
        assert_eq!(delete("a\r\nb\nc", (3, 3)), "a\r\nc");
    }

    #[test]
    fn the_caret_never_stops_inside_a_long_character() {
        let long = format!("e{}", "\u{301}".repeat(200));
        let flags = "\u{1F1E9}\u{1F1EA}".repeat(40);
        let mut b = buffer(&format!("a{long}b{flags}"));
        assert_eq!(b.moved(1, Motion::Right), 1 + long.len());
        assert_eq!(b.moved(1 + long.len(), Motion::Left), 1);
        let end = b.len();
        assert_eq!(b.moved(end, Motion::Left), end - 8);
        b.set_caret(1 + long.len());
        b.delete(Motion::Left);
        assert_eq!(b.text(), format!("ab{flags}"));
    }

    #[test]
    fn moving_lines_keeps_all_carets() {
        let mut b = Buffer::new("a\nb\nc\r\nd\ne", Lang::Plain);
        let caret = |b: &Buffer, line| Sel::caret(b.line_start(line));
        let at = |b: &Buffer| b.sels().iter().map(|s| b.line_of(s.head)).collect::<Vec<_>>();
        b.set_sels(vec![caret(&b, 0), caret(&b, 2), caret(&b, 3)]);
        b.move_lines(true);
        assert_eq!(b.text(), "b\na\ne\nc\r\nd");
        assert_eq!(at(&b), [1, 3, 4]);
        // The last block stays at the end.
        b.move_lines(true);
        assert_eq!(b.text(), "b\ne\na\nc\r\nd");
        assert_eq!(at(&b), [2, 3, 4]);
        b.undo();
        b.undo();
        assert_eq!(b.text(), "a\nb\nc\r\nd\ne");
        b.set_sels(vec![caret(&b, 0), caret(&b, 4)]);
        b.move_lines(false);
        assert_eq!((b.text().as_str(), at(&b)), ("a\nb\nc\r\ne\nd", vec![0, 3]));
    }

    #[test]
    fn a_reload_takes_over_the_line_ending() {
        let mut b = buffer("a\nb\n");
        b.reload("a\r\nb\r\n", UTF_8, false);
        b.newline();
        assert!(b.text().contains("\r\n") && !b.text().replace("\r\n", "").contains('\n'));
    }
}
