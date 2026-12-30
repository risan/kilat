//! The text of one open file: rope, selections, undo history and encoding.

use crate::files;
use crate::syntax::Lang;
use crop::Rope;
use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};
use std::ops::Range;
use std::path::Path;
use unicode_segmentation::GraphemeCursor;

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

    fn boundary(&self, mut at: usize) -> usize {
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

    /// The bytes for the disk. The flag is false when a character does not exist in the encoding.
    pub fn encode(&self) -> (Vec<u8>, bool) {
        let text = self.text();

        if self.encoding == UTF_16LE || self.encoding == UTF_16BE {
            let little = self.encoding == UTF_16LE;
            let units = std::iter::once(0xFEFF)
                .filter(|_| self.bom)
                .chain(text.encode_utf16());

            return (
                units
                    .flat_map(|u| if little { u.to_le_bytes() } else { u.to_be_bytes() })
                    .collect(),
                true,
            );
        }

        if self.encoding == UTF_8 {
            if self.bom {
                let mut bytes = vec![0xEF, 0xBB, 0xBF];
                bytes.extend_from_slice(text.as_bytes());

                return (bytes, true);
            }

            return (text.into_bytes(), true);
        }

        let (bytes, _, unmappable) = self.encoding.encode(&text);

        if unmappable {
            return (text.into_bytes(), false);
        }

        (bytes.into_owned(), true)
    }

    /// Writes the file. Falls back to UTF-8, and returns true, when the text no longer fits the encoding.
    pub fn save(&mut self, path: &Path) -> std::io::Result<bool> {
        let (bytes, fits) = self.encode();
        files::write(path, &bytes)?;

        if !fits {
            self.encoding = UTF_8;
        }

        self.mark_saved();

        Ok(!fits)
    }

    fn splice(&mut self, range: Range<usize>, text: &str) -> String {
        let removed = self.slice(range.clone());
        let line = self.line_of(range.start);
        self.line_changes.push(LineChange {
            line,
            removed: memchr::memchr_iter(b'\n', removed.as_bytes()).count() + 1,
            inserted: memchr::memchr_iter(b'\n', text.as_bytes()).count() + 1,
        });
        self.rope.replace(range, text);

        removed
    }

    /// Applies edits that are sorted and do not overlap, as one undo step.
    pub fn apply(&mut self, edits: Vec<Edit>, after: Vec<Sel>, typing: bool) {
        if edits.iter().all(|e| e.range.is_empty() && e.text.is_empty()) {
            self.set_sels(after);
            return;
        }

        let before = self.sels.clone();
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
        {
            last.changes.extend(changes);
            last.after = after;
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
        });
    }

    pub fn undo(&mut self) -> bool {
        let Some(mut group) = self.undo.pop() else {
            return false;
        };

        for change in group.changes.iter().rev() {
            self.splice(
                change.start..change.start + change.inserted.len(),
                &change.removed,
            );
        }

        group.typing = false;
        self.version += 1;
        self.set_sels(group.before.clone());
        self.redo.push(group);

        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(group) = self.redo.pop() else {
            return false;
        };

        for change in &group.changes {
            self.splice(
                change.start..change.start + change.removed.len(),
                &change.inserted,
            );
        }

        self.version += 1;
        self.set_sels(group.after.clone());
        self.undo.push(group);

        true
    }

    /// Replaces the whole text after a change on disk, as an undo step that counts as saved.
    pub fn reload(&mut self, text: &str) {
        let old = self.text();

        if old != text {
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
            self.apply(vec![edit], sels, false);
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

        // A window is enough for any real grapheme, and keeps this fast in very long lines.
        let from = self.boundary(at.saturating_sub(64).max(start));
        let to = self.boundary((at + 64).min(end));
        let text = self.slice(from..to);
        let mut cursor = GraphemeCursor::new(at - from, text.len(), true);
        let found = if forward {
            cursor.next_boundary(&text, 0)
        } else {
            cursor.prev_boundary(&text, 0)
        };

        match found {
            Ok(Some(offset)) => from + offset,
            _ => {
                if forward {
                    to
                } else {
                    from
                }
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
            .take_while(|c| class(*c) == kind)
            .map(char::len_utf8)
            .sum();
        let after: usize = self
            .rope
            .byte_slice(at..end)
            .chars()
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
    fn apply_around(&mut self, edits: Vec<Edit>) {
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
        let multi_line = self.sels.iter().any(|s| self.lines_of(*s).len() > 1);

        if multi_line {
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
        let width = if self.indent == "\t" { 4 } else { self.indent.len() };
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
            .all(|(_, t)| t.trim().starts_with(open) && t.trim().ends_with(close));
        let column = lines
            .iter()
            .map(|(_, t)| t.len() - t.trim_start().len())
            .min()
            .unwrap_or(0);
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

    /// The text of a line with a line ending, also for the last line of a file.
    fn full_line(&self, line: usize) -> String {
        let mut text = String::new();
        self.read_line(line, &mut text);
        text.push_str(self.eol);

        text
    }

    /// Duplicates the selected lines below, or the selection inside a line.
    pub fn duplicate(&mut self) {
        let mut edits = Vec::new();
        let mut after = Vec::new();
        let mut shift = 0;

        for sel in self.sorted_sels() {
            if !sel.is_empty() {
                let text = self.slice(sel.range());
                let end = sel.range().end;
                after.push(Sel::new(end + shift, end + shift + text.len()));
                shift += text.len();
                edits.push(Edit {
                    range: end..end,
                    text,
                });
                continue;
            }

            let line = self.line_of(sel.head);
            let text = self.full_line(line);
            let start = self.line_start(line);
            after.push(Sel::caret(sel.head + shift + text.len()));
            shift += text.len();
            edits.push(Edit {
                range: start..start,
                text,
            });
        }

        self.apply(edits, after, false);
    }

    pub fn delete_lines(&mut self) {
        let mut edits: Vec<Edit> = Vec::new();

        for line in self.touched_lines() {
            let mut range = self.line_start(line)..self.line_start(line + 1);

            if line + 1 >= self.line_count() && line > 0 {
                let from = self.line_end(line - 1);
                range.start = edits.last().map_or(from, |e| e.range.end.max(from));
            }

            edits.push(Edit {
                range,
                text: String::new(),
            });
        }

        self.apply_around(edits);
        let sels = self.sels.iter().map(|s| Sel::caret(s.head)).collect();
        self.set_sels(sels);
    }

    pub fn move_lines(&mut self, down: bool) {
        let lines = self.lines_of(self.primary());
        let (first, last) = (lines.start, lines.end - 1);

        if (down && last + 1 >= self.line_count()) || (!down && first == 0) {
            return;
        }

        let sel = self.primary();
        let (top, bottom) = if down {
            (first, last + 1)
        } else {
            (first - 1, last)
        };
        let range = self.line_start(top)..self.line_end(bottom);
        let mut order: Vec<usize> = (top..=bottom).collect();

        if down {
            order.rotate_right(1);
        } else {
            order.rotate_left(1);
        }

        let mut texts = Vec::new();

        for line in order {
            let mut text = String::new();
            self.read_line(line, &mut text);
            texts.push(text);
        }

        let step = if down {
            texts[0].len()
        } else {
            self.line_end(top) - self.line_start(top)
        } + self.eol.len();
        let shift = |at: usize| if down { at + step } else { at.saturating_sub(step) };
        let after = vec![Sel::new(shift(sel.anchor), shift(sel.head))];
        self.apply(
            vec![Edit {
                range,
                text: texts.join(self.eol),
            }],
            after,
            false,
        );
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
        let taken = |at: usize| self.sels.iter().any(|s| s.range().start == at);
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

    /// The text for the clipboard. Without a selection it is the whole line.
    pub fn copy_text(&self) -> String {
        let parts: Vec<String> = self
            .sorted_sels()
            .into_iter()
            .map(|s| {
                if s.is_empty() {
                    self.full_line(self.line_of(s.head))
                } else {
                    self.slice(s.range())
                }
            })
            .collect();

        if parts.len() == 1 {
            parts.into_iter().next().unwrap()
        } else {
            parts.join(self.eol)
        }
    }

    pub fn cut(&mut self) -> String {
        let text = self.copy_text();

        if self.sels.iter().all(Sel::is_empty) {
            self.delete_lines();
        } else {
            self.replace_sels(false, |_, sel| (sel.range(), String::new(), 0));
        }

        text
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

    /// Replaces the given matches, which must be sorted, in one undo step.
    pub fn replace_all(&mut self, edits: Vec<Edit>) {
        self.apply_around(edits);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(text: &str) -> Buffer {
        Buffer::new(text, Lang::JavaScript)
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
        b.duplicate();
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
            assert_eq!(b.encode(), (bytes.to_vec(), true));
        }

        assert!(Buffer::from_bytes(b"PK\x03\x04\0\0", Path::new("a.txt")).is_none());
    }

    #[test]
    fn text_that_does_not_fit_the_encoding_becomes_utf8() {
        let (mut b, _) = Buffer::from_bytes(b"caf\xE9", Path::new("a.txt")).unwrap();
        b.set_caret(b.len());
        b.insert("日");
        assert_eq!(b.encode(), ("café日".as_bytes().to_vec(), false));
    }

    #[test]
    fn reload_changes_only_the_middle_and_counts_as_saved() {
        let mut b = buffer("aaa é bbb");
        b.set_caret(1);
        b.reload("aaa è bbb");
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
}
