//! The code editor: draws the visible lines and turns mouse and arrow keys into selections.

use super::{Cursor, Mods, Scroll, Ui};
use crate::app::Action;
use kilat_core::buffer::{Buffer, LineChange, MAX_CARETS, Motion, Sel, Spot};
use kilat_core::canvas::{Rect, mix, with_alpha};
use kilat_core::git::Hunk;
use kilat_core::search::{Replacer, find_in};
use kilat_core::syntax::{Highlighter, Kind, Lang, Span, StateId};
use regex::Regex;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Longer lines are drawn without colours.
const MAX_COLORED_LINE: usize = 20_000;
pub const MAX_FOUND: usize = 100_000;
/// The bytes in a part of a line that is not wrapped.
const PART: usize = 1 << 10;
const MAX_LONG_LINES: usize = 4;
/// Time per frame to colour lines above the screen, after a jump far down.
const LEX_BUDGET: Duration = Duration::from_millis(6);
/// The bytes after which the time is looked at.
const LEX_STEP: usize = 8 << 10;

pub struct Editor {
    pub buffer: Buffer,
    lang: Lang,
    highlighter: Highlighter,
    /// The lexer state at the start of each line, as far as it is known.
    states: Vec<StateId>,
    /// After an edit: the next line to lex again, and the first line whose old state may still be right.
    relex: Option<(usize, usize)>,
    pub scroll: Scroll,
    wrap: bool,
    /// With wrapping: the first screen row of each line, and the total at the end.
    rows: Vec<u32>,
    wrap_width: f32,
    widest: f32,
    text_area: Rect,
    row_height: i32,
    /// The committed version of the file, to mark changed lines.
    pub base: Option<Arc<str>>,
    pub hunks: Vec<Hunk>,
    pub hunks_version: Option<u64>,
    pub found: Vec<Range<usize>>,
    /// The version of the text and the pattern that `found` belongs to.
    found_for: Option<(u64, Regex)>,
    /// The brackets next to the caret, and the version of the text and the caret they belong to.
    bracket: Option<(usize, usize)>,
    bracket_for: Option<(u64, usize)>,
    /// The name under the mouse while Ctrl is down.
    pub link: Option<Range<usize>>,
    /// The part that was selected first, while the mouse extends by words or lines.
    drag_unit: Option<(Range<usize>, u32)>,
    /// Where the mouse started to select a block of columns: the screen row and x.
    drag_block: Option<(usize, f32)>,
    reveal: Option<Reveal>,
    /// The layouts of very long lines on the screen: the version of the text, the line and its layout.
    long_lines: RefCell<Vec<(u64, usize, Rc<Layout>)>>,
}

/// A line of text in parts. With wrapping, each part is a row on the screen. Otherwise only a very
/// long line has more than one, so that not all of it has to be measured and drawn.
struct Layout {
    text: String,
    parts: Vec<Part>,
}

#[derive(Clone, Copy)]
struct Part {
    start: usize,
    x: f32,
}

impl Layout {
    /// The part with a byte.
    fn part_at(&self, byte: usize) -> usize {
        self.parts.partition_point(|p| p.start <= byte) - 1
    }

    fn range(&self, part: usize) -> Range<usize> {
        let end = self.parts.get(part + 1).map_or(self.text.len(), |p| p.start);

        self.parts[part].start..end
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Reveal {
    /// Scroll as little as possible.
    Near,
    /// Put the caret in the middle, after a jump.
    Center,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Vertical {
    Up,
    Down,
    PageUp,
    PageDown,
}

impl Editor {
    pub fn new(buffer: Buffer, lang: Lang, wrap: bool) -> Self {
        Self {
            buffer,
            lang,
            highlighter: Highlighter::new(lang),
            states: vec![StateId::default()],
            relex: None,
            scroll: Scroll::default(),
            wrap,
            rows: Vec::new(),
            wrap_width: 0.0,
            widest: 0.0,
            text_area: Rect::default(),
            row_height: 1,
            base: None,
            hunks: Vec::new(),
            hunks_version: None,
            found: Vec::new(),
            found_for: None,
            bracket: None,
            bracket_for: None,
            link: None,
            drag_unit: None,
            drag_block: None,
            reveal: None,
            long_lines: RefCell::default(),
        }
    }

    pub fn lang(&self) -> Lang {
        self.lang
    }

    pub fn set_lang(&mut self, lang: Lang) {
        self.lang = lang;
        self.highlighter = Highlighter::new(lang);
        self.states = vec![StateId::default()];
        self.relex = None;
    }

    pub fn wraps(&self) -> bool {
        self.wrap
    }

    pub fn set_wrap(&mut self, wrap: bool) {
        self.wrap = wrap;
        self.long_lines.take();
        self.wrap_width = 0.0;
        self.widest = 0.0;
        self.reveal = Some(Reveal::Near);
    }

    pub fn reveal_caret(&mut self) {
        self.reveal = Some(Reveal::Near);
    }

    /// Moves the caret to a place that may be far away.
    /// Puts the caret at a place, or selects it when it is more than a point.
    pub fn go_to(&mut self, line: usize, spot: Spot) {
        let line = line.min(self.buffer.line_count() - 1);
        let (start, end) = (self.buffer.line_start(line), self.buffer.line_end(line));
        let bytes = match spot {
            Spot::Bytes(range) => range,
            Spot::Column(column) => {
                let text = self.buffer.rope().byte_slice(start..end);
                let byte = text.chars().take(column).map(char::len_utf8).sum();

                byte..byte
            }
        };

        if bytes.is_empty() {
            self.buffer.set_caret((start + bytes.start).min(end));
            self.reveal = Some(Reveal::Center);
        } else {
            let place = |byte: usize| self.buffer.boundary((start + byte).min(self.buffer.len()));
            self.select(place(bytes.start)..place(bytes.end));
        }
    }

    pub fn select(&mut self, range: Range<usize>) {
        self.buffer.set_sels(vec![Sel::new(range.start, range.end)]);
        self.reveal = Some(Reveal::Center);
    }

    /// Brings the caches in line with the edits since the last call.
    fn apply_changes(&mut self, ui: &mut Ui) {
        let changes = std::mem::take(&mut self.buffer.line_changes);

        if changes.is_empty() {
            return;
        }

        self.link = None;

        for change in &changes {
            self.shift_states(*change);
        }

        if self.wrap && !self.rows.is_empty() {
            // 0 stands for a line that has to be measured again.
            let mut heights: Vec<u32> = self.rows.windows(2).map(|w| w[1] - w[0]).collect();

            for change in &changes {
                let from = change.line.min(heights.len());
                let to = (change.line + change.removed).min(heights.len());
                heights.splice(from..to, std::iter::repeat_n(0, change.inserted));
            }

            self.fill_rows(ui, heights);
        }
    }

    /// Sets `rows` from the heights of the lines, and measures those with height 0.
    fn fill_rows(&mut self, ui: &mut Ui, mut heights: Vec<u32>) {
        heights.resize(self.buffer.line_count(), 0);
        let mut line = String::new();
        let mut total = 0;
        self.rows.clear();
        self.rows.push(0);

        for (i, height) in heights.into_iter().enumerate() {
            total += if height == 0 {
                self.buffer.read_line(i, &mut line);
                self.parts(ui, &line).len() as u32
            } else {
                height
            };
            self.rows.push(total);
        }
    }

    fn shift_states(&mut self, change: LineChange) {
        let LineChange {
            line,
            removed,
            inserted,
        } = change;

        if line >= self.states.len() {
            return;
        }

        let end = (line + removed).min(self.states.len());
        let known_after = end < self.states.len();
        self.states.splice(
            line + 1..end.max(line + 1),
            std::iter::repeat_n(StateId::default(), inserted - 1),
        );

        if !known_after {
            // Nothing below is known, so the unknown lines are simply forgotten.
            self.states.truncate(line + 1);

            if self.relex.is_some_and(|(from, _)| from >= line) {
                self.relex = None;
            }

            return;
        }

        let stable = line + inserted;
        self.relex = Some(match self.relex {
            None => (line, stable),
            Some((from, old)) => {
                let old = if old > line {
                    (old + inserted).saturating_sub(removed).max(stable)
                } else {
                    stable
                };
                (from.min(line), old)
            }
        });
    }

    /// Makes the states up to `last` known, as far as the time allows. False when there is more to do.
    fn lex_to(&mut self, last: usize, started: Instant) -> bool {
        let mut text = String::new();
        let mut size = 0;

        loop {
            let line = match self.relex {
                Some((line, _)) if line <= last => line,
                _ if self.states.len() <= last => self.states.len() - 1,
                _ => return true,
            };

            if size > LEX_STEP {
                size = 0;

                if started.elapsed() > LEX_BUDGET {
                    return false;
                }
            }

            self.buffer.read_line(line, &mut text);
            // An empty line costs time too.
            size += text.len() + 32;
            let next = self.highlighter.state_after(self.states[line], &text);

            if let Some((_, stable)) = self.relex.filter(|r| r.0 == line) {
                if line + 1 >= self.states.len() {
                    self.relex = None;
                    continue;
                }

                let same = self.states[line + 1] == next;
                self.states[line + 1] = next;
                self.relex = if same && line + 1 >= stable {
                    None
                } else {
                    Some((line + 1, stable))
                };
            } else {
                self.states.push(next);
            }
        }
    }

    fn tab_width(&self, ui: &mut Ui) -> f32 {
        let font = ui.code_font();
        ui.text.advance(font) * self.buffer.tab_width as f32
    }

    fn layout(&self, ui: &mut Ui, line: usize) -> Rc<Layout> {
        let version = self.buffer.version();
        let mut kept = self.long_lines.borrow_mut();
        kept.retain(|l| l.0 == version);

        if let Some(found) = kept.iter().find(|l| l.1 == line) {
            return found.2.clone();
        }

        let mut text = String::new();
        self.buffer.read_line(line, &mut text);
        let parts = self.parts(ui, &text);
        let layout = Rc::new(Layout { text, parts });

        if layout.text.len() > MAX_COLORED_LINE {
            if kept.len() == MAX_LONG_LINES {
                kept.remove(0);
            }

            kept.push((version, line, layout.clone()));
        }

        layout
    }

    /// Divides a line; the first part always starts at 0.
    fn parts(&self, ui: &mut Ui, line: &str) -> Vec<Part> {
        let mut parts = vec![Part { start: 0, x: 0.0 }];

        let font = ui.code_font();
        let advance = ui.text.advance(font);
        let width = self.wrap_width;
        let tab = self.tab_width(ui);

        if !self.wrap {
            let mut start = 0;
            let mut x = 0.0;

            while line.len() - start > 2 * PART {
                let mut end = start + PART;

                while !line.is_char_boundary(end) {
                    end -= 1;
                }

                // Behind a tab, the next tabs are at the same places as from the start of the line.
                if let Some(at) = line[start..end].rfind('\t') {
                    end = start + at + 1;
                }

                x += ui.text.width_from(font, &line[start..end], x, tab);
                start = end;
                parts.push(Part { start, x });
            }

            return parts;
        }

        let tabs = line.bytes().filter(|b| *b == b'\t').count();

        if (line.len() + tabs * (self.buffer.tab_width - 1)) as f32 * advance <= width {
            return parts;
        }

        let mut start = 0;
        let mut x = 0.0;
        let mut space = None;

        for (i, c) in line.char_indices() {
            let end = i + c.len_utf8();
            let step = if c.is_ascii() && c != '\t' {
                advance
            } else {
                ui.text.width_from(font, &line[i..end], x, tab)
            };

            if x + step > width && i > start {
                start = space.filter(|s| *s > start).unwrap_or(i);
                parts.push(Part { start, x: 0.0 });
                x = ui.text.width_from(font, &line[start..i], 0.0, tab);
                space = None;
            }

            x += step;

            if matches!(c, ' ' | '\t' | '-') {
                space = Some(end);
            }
        }

        parts
    }

    fn update_wrap(&mut self, ui: &mut Ui, width: f32) {
        if !self.wrap || (self.wrap_width == width && !self.rows.is_empty()) {
            return;
        }

        self.wrap_width = width;
        self.long_lines.take();
        self.fill_rows(ui, Vec::new());
    }

    fn row_count(&self) -> usize {
        if self.wrap {
            *self.rows.last().unwrap_or(&1) as usize
        } else {
            self.buffer.line_count()
        }
    }

    fn first_row(&self, line: usize) -> usize {
        if self.wrap {
            self.rows.get(line).or(self.rows.last()).copied().unwrap_or(0) as usize
        } else {
            line
        }
    }

    fn line_at_row(&self, row: usize) -> usize {
        let last = self.buffer.line_count() - 1;

        if !self.wrap {
            return row.min(last);
        }

        (self.rows.partition_point(|r| *r as usize <= row).max(1) - 1).min(last)
    }

    /// The screen row and x of a byte offset.
    fn locate(&self, ui: &mut Ui, offset: usize) -> (usize, f32) {
        let line = self.buffer.line_of(offset);
        let layout = self.layout(ui, line);
        let column = (offset - self.buffer.line_start(line)).min(layout.text.len());
        let index = layout.part_at(column);
        let part = layout.parts[index];
        let font = ui.code_font();
        let tab = self.tab_width(ui);
        let row = self.first_row(line) + if self.wrap { index } else { 0 };
        let width = ui
            .text
            .width_from(font, &layout.text[part.start..column], part.x, tab);

        (row, part.x + width)
    }

    fn offset_at_row(&self, ui: &mut Ui, row: usize, x: f32) -> usize {
        let line = self.line_at_row(row);
        let at = self.offset_in_row(ui, row, x);
        let next = row + 1;

        // The end of a wrapped row belongs to the next row.
        if self.wrap && next < self.row_count() && self.line_at_row(next) == line {
            let layout = self.layout(ui, line);
            let part = next - self.first_row(line);

            // The text can be newer than the rows, and shorter.
            if part < layout.parts.len() && at == self.buffer.line_start(line) + layout.range(part).start {
                return self.buffer.moved(at, Motion::Left);
            }
        }

        at
    }

    /// The same, but the end of a wrapped row is a place in that row, as for the end of a selection.
    fn offset_in_row(&self, ui: &mut Ui, row: usize, x: f32) -> usize {
        let line = self.line_at_row(row);
        let layout = self.layout(ui, line);
        let index = if self.wrap {
            row.saturating_sub(self.first_row(line))
                .min(layout.parts.len() - 1)
        } else {
            layout.parts.partition_point(|p| p.x <= x).max(1) - 1
        };
        let part = layout.range(index);
        let text = &layout.text[part.clone()];
        let font = ui.code_font();
        let tab = self.tab_width(ui);
        let column = ui.text.offset_at(font, text, x - layout.parts[index].x, tab);

        self.buffer.line_start(line) + part.start + column
    }

    pub fn offset_at(&self, ui: &mut Ui, x: i32, y: i32) -> usize {
        let (row, x) = self.point(x, y);

        self.offset_at_row(ui, row, x)
    }

    pub fn move_vertical(&mut self, ui: &mut Ui, motion: Vertical, extend: bool) {
        self.apply_changes(ui);
        let page = (self.text_area.h / self.row_height).max(2) as isize - 1;
        let step = match motion {
            Vertical::Up => -1,
            Vertical::Down => 1,
            Vertical::PageUp => -page,
            Vertical::PageDown => page,
        };
        let last = self.row_count() as isize - 1;
        let sels = self.buffer.sels().to_vec();
        let moved = sels
            .into_iter()
            .map(|sel| self.moved_vertical(ui, sel, step, last, extend))
            .collect();
        self.buffer.set_sels(moved);
        self.reveal_caret();
    }

    fn moved_vertical(&self, ui: &mut Ui, sel: Sel, step: isize, last: isize, extend: bool) -> Sel {
        let (row, x) = self.locate(ui, sel.head);
        let goal = sel.goal.unwrap_or(x);
        let to = row as isize + step;
        let head = if to < 0 {
            0
        } else if to > last {
            self.buffer.len()
        } else {
            self.offset_at_row(ui, to as usize, goal)
        };

        Sel {
            anchor: if extend { sel.anchor } else { head },
            head,
            goal: Some(goal),
        }
    }

    /// Adds a caret on the line above or below.
    pub fn add_caret(&mut self, ui: &mut Ui, down: bool) {
        self.apply_changes(ui);
        let last = self.row_count() as isize - 1;
        let mut sels = self.buffer.sels().to_vec();
        let edge = *if down {
            sels.iter().max_by_key(|s| s.head).unwrap()
        } else {
            sels.iter().min_by_key(|s| s.head).unwrap()
        };
        sels.push(self.moved_vertical(ui, edge, if down { 1 } else { -1 }, last, false));
        self.buffer.set_sels(sels);
        self.reveal_caret();
    }

    pub fn mouse_down(&mut self, ui: &mut Ui, x: i32, y: i32, clicks: u32, mods: Mods) {
        let at = self.offset_at(ui, x, y);

        // A click on the line numbers selects the whole line.
        let clicks = if x < self.text_area.x - ui.px(8.0) {
            3
        } else {
            clicks
        };
        let unit = self.unit(at, clicks);

        if mods.alt && mods.shift {
            self.drag_block = Some(self.point(x, y));
            self.buffer.set_caret(at);
        } else if mods.alt {
            let mut sels = self.buffer.sels().to_vec();
            sels.push(Sel::new(unit.start, unit.end));
            self.buffer.set_sels(sels);
        } else if mods.shift {
            let anchor = self.buffer.primary().anchor;
            self.buffer.set_sels(vec![Sel::new(anchor, at)]);
            self.drag_unit = Some((anchor..anchor, 1));
            return;
        } else {
            self.buffer.set_sels(vec![Sel::new(unit.start, unit.end)]);
        }

        self.drag_unit = Some((unit, clicks));
    }

    fn unit(&self, at: usize, clicks: u32) -> Range<usize> {
        match clicks {
            1 => at..at,
            2 => self.buffer.word_range(at),
            _ => {
                let line = self.buffer.line_of(at);
                self.buffer.line_start(line)..self.buffer.line_start(line + 1)
            }
        }
    }

    /// The screen row and the x in the text of a mouse position.
    fn point(&self, x: i32, y: i32) -> (usize, f32) {
        let row =
            ((y - self.text_area.y) as f64 + self.scroll.y).max(0.0) as usize / self.row_height as usize;
        let x = (x - self.text_area.x) as f32 + self.scroll.x as f32;

        (row.min(self.row_count().saturating_sub(1)), x)
    }

    /// Selects the same columns in all rows between the start and the mouse.
    fn select_block(&mut self, ui: &mut Ui, from: (usize, f32), to: (usize, f32)) {
        let rows = from.0.abs_diff(to.0).min(MAX_CARETS - 1);
        let mut sels: Vec<Sel> = (0..=rows)
            .map(|i| if to.0 < from.0 { from.0 - i } else { from.0 + i })
            .map(|row| {
                let anchor = self.offset_in_row(ui, row, from.1);
                Sel::new(anchor, self.offset_in_row(ui, row, to.1))
            })
            .collect();

        // A caret in a row that is too short would stand for the whole line on the clipboard.
        if sels.iter().any(|s| !s.is_empty()) {
            sels.retain(|s| !s.is_empty());
        }

        self.buffer.set_sels(sels);
    }

    pub fn mouse_drag(&mut self, ui: &mut Ui, x: i32, y: i32) {
        if let Some(from) = self.drag_block {
            let to = self.point(x, y);
            self.select_block(ui, from, to);
            self.reveal = Some(Reveal::Near);
            return;
        }

        let Some((first, clicks)) = self.drag_unit.clone() else {
            return;
        };

        let at = self.offset_at(ui, x, y);
        let unit = self.unit(at, clicks);
        let sel = if unit.start < first.start {
            Sel::new(first.end, unit.start)
        } else {
            Sel::new(first.start, unit.end.max(first.end))
        };
        let mut sels = self.buffer.sels().to_vec();
        *sels.last_mut().unwrap() = sel;
        self.buffer.set_sels(sels);
        self.reveal = Some(Reveal::Near);
    }

    pub fn mouse_up(&mut self) {
        self.drag_unit = None;
        self.drag_block = None;
    }

    /// Finds all matches again when the text or the pattern changed.
    pub fn update_found(&mut self, pattern: Option<&Regex>) {
        let Some(pattern) = pattern else {
            self.found.clear();
            self.found_for = None;
            return;
        };

        let version = self.buffer.version();

        if let Some((old, with)) = &self.found_for
            && *old == version
            && with.as_str() == pattern.as_str()
        {
            return;
        }

        let text = self.buffer.text();
        self.found.clear();
        self.found
            .extend(find_in(pattern, &text, self.searched()).take(MAX_FOUND));
        self.found_for = Some((version, pattern.clone()));
    }

    /// Limits the search to a part of the text, or lifts the limit.
    pub fn set_scope(&mut self, scope: Option<Range<usize>>) {
        self.buffer.scope = scope;
        self.found_for = None;
    }

    /// The part of the text to search.
    fn searched(&self) -> Range<usize> {
        self.buffer.scope.clone().unwrap_or(0..self.buffer.len())
    }

    /// Selects the next match after the caret, or the one before it.
    pub fn find_next(&mut self, forward: bool, stay: bool) {
        if self.found.is_empty() {
            return;
        }

        let sel = self.buffer.primary().range();
        let count = self.found.len();
        let index = if forward {
            let from = if stay {
                sel.start
            } else {
                sel.end.max(sel.start + !sel.is_empty() as usize)
            };
            self.found.partition_point(|m| m.start < from) % count
        } else {
            (self.found.partition_point(|m| m.start < sel.start) + count - 1) % count
        };
        let mut range = self.found[index].clone();

        if count == MAX_FOUND
            && let Some(other) = self.find_beyond(&sel, forward)
        {
            range = other;
        }

        let row = self.first_row(self.buffer.line_of(range.start).min(self.buffer.line_count() - 1));
        let y = row as f64 * self.row_height as f64;
        let visible =
            y >= self.scroll.y && y + self.row_height as f64 <= self.scroll.y + self.text_area.h as f64;
        self.select(range);

        if visible {
            self.reveal = Some(Reveal::Near);
        }
    }

    /// The next match when it is not in the list of the first `MAX_FOUND`.
    fn find_beyond(&self, sel: &Range<usize>, forward: bool) -> Option<Range<usize>> {
        let pattern = &self.found_for.as_ref()?.1;
        let last = self.found.last()?;
        let is_past = if forward {
            sel.end > last.start
        } else {
            sel.start > last.end
        };
        let wraps_back = !forward && sel.start <= self.found[0].start;

        if !is_past && !wraps_back {
            return None;
        }

        let text = self.buffer.text();
        let end = self.searched().end;

        if forward {
            find_in(pattern, &text, sel.end..end).next()
        } else {
            find_in(pattern, &text, last.end..end)
                .take_while(|m| wraps_back || m.start < sel.start)
                .last()
        }
    }

    /// The number of the selected match, starting at 1.
    pub fn found_index(&self) -> Option<usize> {
        let sel = self.buffer.primary().range();
        self.found
            .binary_search_by_key(&(sel.start, sel.end), |m| (m.start, m.end))
            .ok()
            .map(|i| i + 1)
    }

    /// Replaces the selected match, or all of them. None when the text would become too large; then
    /// nothing changes.
    pub fn replace(&mut self, replacer: &Replacer, all: bool) -> Option<usize> {
        let text = self.buffer.text();
        let mut within = self.searched();

        if !all {
            let own = self.buffer.primary().range();

            // A match can overlap the ones that are shown: `aa` in `aaa`.
            if !find_in(&replacer.pattern, &text, within)
                .take_while(|found| found.start <= own.start)
                .any(|found| found == own)
            {
                return Some(0);
            }

            within = own;
        }

        let (edits, count) = replacer.edits(&text, self.buffer.eol, within)?;

        if count > 0 {
            self.buffer.apply_around(edits);

            if !all {
                let end = self.buffer.primary().range().end;
                self.buffer.set_caret(end);
            }
        }

        Some(count)
    }

    /// Jumps to the next or previous group of changed lines.
    pub fn go_to_change(&mut self, forward: bool) -> bool {
        let line = self.buffer.line_of(self.buffer.primary().head) as u32;
        let hunk = if forward {
            self.hunks
                .iter()
                .find(|h| h.after.start > line)
                .or(self.hunks.first())
        } else {
            self.hunks
                .iter()
                .rfind(|h| h.after.start < line)
                .or(self.hunks.last())
        };
        let Some(start) = hunk.map(|h| h.after.start as usize) else {
            return false;
        };

        self.go_to(start, Spot::Bytes(0..0));

        true
    }

    pub fn motion(&mut self, motion: Motion, extend: bool) {
        self.buffer.move_carets(motion, extend);
        self.reveal_caret();
    }

    pub fn draw(&mut self, ui: &mut Ui, area: Rect, focused: bool) {
        let theme = ui.theme;
        let font = ui.code_font();
        let advance = ui.text.advance(font);
        let row_height = ui.row_height();
        let digits = (self.buffer.line_count().ilog10() + 1).max(3);
        let gutter = (digits as f32 * advance) as i32 + ui.px(38.0);
        let mut text_area = area;
        text_area.cut_left(gutter);
        self.row_height = row_height;
        self.text_area = text_area;
        ui.canvas.fill(area, theme.editor);

        self.apply_changes(ui);
        self.update_wrap(ui, text_area.w as f32 - ui.px(18.0) as f32);
        let blank_below = (text_area.h - row_height * 2).max(0) as f64;
        let height = self.row_count() as f64 * row_height as f64 + blank_below;
        let width = if self.wrap {
            0.0
        } else {
            self.widest as f64 + 60.0 * ui.scale as f64
        };
        self.scroll.set_size(text_area, width, height);

        if let Some(reveal) = self.reveal.take() {
            let (row, x) = self.locate(ui, self.buffer.primary().head);
            let top = row as f64 * row_height as f64;
            let bottom = top + row_height as f64;

            if !self.wrap {
                self.widest = self.widest.max(x);
                self.scroll
                    .set_size(text_area, self.widest as f64 + 60.0 * ui.scale as f64, height);
                self.scroll.reveal_x(x as f64, x as f64, 40.0 * ui.scale as f64);
            }

            if reveal == Reveal::Center {
                self.scroll.reveal_y(top, bottom, text_area.h as f64 * 0.35);
            } else {
                self.scroll.reveal_y(top, bottom, row_height as f64 * 2.0);
            }

            let far = text_area.h as f64 * 3.0;
            self.scroll.skip_long_way(far);
        }

        ui.animating |= self.scroll.tick(ui.now);
        let first_row = (self.scroll.y / row_height as f64) as usize;
        let last_row = ((self.scroll.y + area.h as f64) / row_height as f64) as usize;
        let first_line = self.line_at_row(first_row);
        let last_line = self.line_at_row(last_row);

        if !self.lex_to(last_line, ui.now) {
            ui.animating = true;
        }

        self.draw_rows(ui, area, font, (first_line, last_line));

        if self.scroll.x > 0.5 {
            let shade = with_alpha(theme.shadow, if theme.dark { 60 } else { 20 });
            ui.canvas
                .fill(Rect::new(text_area.x - 1, area.y, 1, area.h), shade);
        }

        self.draw_carets(ui, focused);
        self.draw_marks(ui, area);
        ui.hit(area, Action::View, Cursor::Text);
        let numbers = Rect::new(area.x, area.y, gutter - ui.px(8.0), area.h);
        ui.hit(numbers, Action::View, Cursor::Arrow);
        self.scroll
            .draw_bars(ui, |v| Action::Scrollbar(crate::app::ScrollId::View, v));
    }

    fn draw_rows(&mut self, ui: &mut Ui, area: Rect, font: crate::text::Font, lines: (usize, usize)) {
        let theme = ui.theme;
        let row_height = self.row_height;
        let text_area = self.text_area;
        let tab = self.tab_width(ui);
        let advance = ui.text.advance(font);
        let caret_line = self.buffer.line_of(self.buffer.primary().head);
        let bracket = self.bracket();
        let same = self.same_words();
        let current = self.buffer.primary().range();
        let mut spans = Vec::new();
        let origin = text_area.x as f32 - self.scroll.x as f32;

        let scrolled = self.scroll.y;
        let row_y = |row: usize| area.y + (row as f64 * row_height as f64 - scrolled).round() as i32;
        // Headings and strong text in Markdown.
        let bold = ui.bold_code_font();
        let bold = if ui.text.advance(bold) == advance {
            bold
        } else {
            font
        };

        for line in lines.0..=lines.1 {
            let first = self.first_row(line);
            let end = if self.wrap {
                self.first_row(line + 1)
            } else {
                first + 1
            };

            // The window is drawn in bands, and most lines are not in this one.
            if row_y(end) <= ui.canvas.clip().y || row_y(first) >= ui.canvas.clip().bottom() {
                continue;
            }

            let layout = self.layout(ui, line);
            let text = &layout.text;

            if line < self.states.len() && text.len() <= MAX_COLORED_LINE {
                self.highlighter.line(self.states[line], text, &mut spans);
            } else {
                spans.clear();
                spans.push(Span {
                    end: text.len() as u32,
                    kind: Kind::Text,
                });
            }

            let start = self.buffer.line_start(line);
            let words = same
                .as_ref()
                .map_or_else(Vec::new, |same| same.places(text, start));

            for (index, part) in layout.parts.iter().enumerate() {
                let Range { start: from, end: to } = layout.range(index);
                let y = row_y(first + if self.wrap { index } else { 0 });
                let row = Rect::new(area.x, y, area.w, row_height);

                if row.intersect(ui.canvas.clip()).is_empty() {
                    if self.wrap {
                        continue;
                    }

                    break;
                }

                if (self.wrap || index == 0) && line == caret_line && self.buffer.primary().is_empty() {
                    ui.canvas.fill(row, theme.line);
                }

                if index == 0 {
                    self.draw_gutter(ui, row, line, line == caret_line);
                }

                if !self.wrap {
                    self.widest = self.widest.max(part.x);
                    let next = layout.parts.get(index + 1);

                    if next.is_some_and(|n| origin + n.x < text_area.x as f32) {
                        continue;
                    }

                    if origin + part.x > text_area.right() as f32 {
                        self.widest = self.widest.max(layout.parts[layout.parts.len() - 1].x);
                        break;
                    }
                }

                let old = ui
                    .canvas
                    .push_clip(Rect::new(text_area.x - 1, area.y, text_area.w + 1, area.h));
                let last_part = index + 1 == layout.parts.len();
                let whole = start + from..start + to;

                let place = Marks {
                    font,
                    tab,
                    origin: origin + part.x,
                    start: part.x,
                    row,
                    text: &text[from..to],
                    whole: whole.clone(),
                };

                for word in &words {
                    place.fill(ui, word, 0.0, theme.hover);
                }

                for sel in self.buffer.sels().iter().filter(|s| !s.is_empty()) {
                    // The line ending is part of the selection.
                    let extra = if last_part { advance * 0.6 } else { 0.0 };
                    place.fill(ui, &sel.range(), extra, theme.selection);
                }

                let at = self.found.partition_point(|m| m.end <= whole.start);

                for found in self.found[at..].iter().take_while(|m| m.start < whole.end) {
                    let color = if *found == current {
                        theme.found_current
                    } else {
                        theme.found
                    };
                    place.fill(ui, found, 0.0, color);
                }

                for at in bracket.into_iter().flat_map(|b| [b.0, b.1]) {
                    place.fill(ui, &(at..at + 1), 0.0, theme.active);
                }

                if index == 0 {
                    self.draw_indent_guides(ui, row, origin, text, advance);
                }

                let baseline = ui.text.baseline(font, row.y, row.h);
                let mut x = origin + part.x;
                let mut done = from;

                for span in &spans {
                    let end = (span.end as usize).min(to);

                    if end <= done {
                        continue;
                    }

                    let piece = &text[done..end];
                    let color = theme.syntax(span.kind);
                    let font = if matches!(span.kind, Kind::Heading | Kind::Strong) {
                        bold
                    } else {
                        font
                    };
                    x = ui
                        .text
                        .draw_tabs(&mut ui.canvas, font, (x, origin, tab), baseline, piece, color);
                    done = end;
                }

                self.widest = self.widest.max(x - origin);

                if let Some(link) = &self.link {
                    let line_range = link.start.max(whole.start)..link.end.min(whole.end);

                    if line_range.start < line_range.end {
                        let left =
                            ui.text
                                .width_from(font, &text[from..line_range.start - start], part.x, tab);
                        let right =
                            ui.text
                                .width_from(font, &text[from..line_range.end - start], part.x, tab);
                        let under = Rect::new(
                            (origin + part.x + left) as i32,
                            baseline + ui.px(2.0),
                            (right - left) as i32,
                            ui.px(1.0).max(1),
                        );
                        ui.canvas.fill(under, theme.accent);
                    }
                }

                ui.canvas.set_clip(old);
            }
        }
    }

    fn bracket(&mut self) -> Option<(usize, usize)> {
        let key = (self.buffer.version(), self.buffer.primary().head);

        if self.bracket_for != Some(key) {
            self.bracket = self.buffer.matching_bracket(key.1);
            self.bracket_for = Some(key);
        }

        self.bracket
    }

    fn same_words(&self) -> Option<SameWord> {
        const MOST: usize = 200;

        // The matches of a search are marked already, and several carets have their own marks.
        if self.found_for.is_some() || self.buffer.sels().len() > 1 {
            return None;
        }

        let primary = self.buffer.primary();
        let whole = primary.is_empty();
        let own = if whole {
            // One letter more, so that a part of a longer word does not count as a word.
            self.buffer.word_near(primary.head, MOST + 1)
        } else {
            primary.range()
        };

        if !(2..=MOST).contains(&own.len()) {
            return None;
        }

        let text = self.buffer.slice(own.clone());
        let fits = if whole {
            text.chars().all(|c| c.is_alphanumeric() || c == '_')
        } else {
            !text.contains('\n') && !text.trim().is_empty()
        };

        fits.then_some(SameWord { text, own, whole })
    }

    fn draw_gutter(&self, ui: &mut Ui, row: Rect, line: usize, current: bool) {
        let theme = ui.theme;
        let font = ui.code_font();
        let number = (line + 1).to_string();
        let width = ui.text.width(font, &number);
        let right = self.text_area.x - ui.px(20.0);
        let baseline = ui.text.baseline(font, row.y, row.h);
        let color = if current { theme.text } else { theme.faint };
        ui.text.draw(
            &mut ui.canvas,
            font,
            right as f32 - width,
            baseline,
            &number,
            color,
        );

        let at = self.hunks.partition_point(|h| h.after.end < line as u32);

        for hunk in self.hunks[at..].iter().take(2) {
            let bar = Rect::new(self.text_area.x - ui.px(12.0), row.y, ui.px(3.0), row.h);

            if hunk.after.is_empty() {
                let above = hunk.after.start == line as u32;

                if above || (hunk.after.start == line as u32 + 1 && line + 1 == self.buffer.line_count()) {
                    let y = if above { row.y } else { row.bottom() } - ui.px(2.0);
                    ui.canvas.fill(
                        Rect::new(bar.x - ui.px(2.0), y, ui.px(8.0), ui.px(4.0)),
                        theme.deleted,
                    );
                }
            } else if hunk.after.contains(&(line as u32)) {
                let color = if hunk.before.is_empty() {
                    theme.added
                } else {
                    theme.modified
                };
                ui.canvas.fill(bar, color);
            }
        }
    }

    fn draw_indent_guides(&self, ui: &mut Ui, row: Rect, origin: f32, text: &str, advance: f32) {
        let tab = self.buffer.tab_width;
        let unit = if self.buffer.indent == "\t" {
            tab
        } else {
            self.buffer.indent.len().max(2)
        };
        let mut columns = 0;

        for b in text.bytes() {
            match b {
                b' ' => columns += 1,
                b'\t' => columns = (columns / tab + 1) * tab,
                _ => break,
            }
        }

        let color = mix(ui.theme.editor, ui.theme.faint, 70);

        for column in (unit..columns).step_by(unit) {
            let x = (origin + column as f32 * advance) as i32;
            ui.canvas.fill(Rect::new(x, row.y, 1, row.h), color);
        }
    }

    fn draw_carets(&mut self, ui: &mut Ui, focused: bool) {
        if !focused {
            return;
        }

        let old = ui.canvas.push_clip(Rect::new(
            self.text_area.x - 2,
            self.text_area.y,
            self.text_area.w,
            self.text_area.h,
        ));
        let width = ui.px(2.0).max(1);
        let first = self
            .buffer
            .line_start(self.line_at_row((self.scroll.y / self.row_height as f64) as usize));
        let sels = self.buffer.sels().to_vec();

        for (i, sel) in sels.iter().enumerate() {
            let primary = i + 1 == sels.len();

            // Many carets far above the screen should not cost time.
            if !primary && sel.head < first {
                continue;
            }

            let (row, x) = self.locate(ui, sel.head);
            let y = self.text_area.y as f64 + row as f64 * self.row_height as f64 - self.scroll.y;

            if y > self.text_area.bottom() as f64 && !primary {
                continue;
            }

            let x = self.text_area.x as f32 + x - self.scroll.x as f32;
            ui.caret(Rect::new(
                x.round() as i32 - 1,
                y.round() as i32,
                width,
                self.row_height,
            ));
        }

        ui.canvas.set_clip(old);
    }

    /// Small marks next to the scroll bar for changes and matches.
    fn draw_marks(&self, ui: &mut Ui, area: Rect) {
        let theme = ui.theme;
        let total = self
            .buffer
            .line_count()
            .max(area.h as usize / self.row_height as usize) as f32;
        let place = |line: usize| area.y + (line as f32 / total * area.h as f32) as i32;
        let (narrow, thick) = (ui.px(3.0), ui.px(2.0).max(2));

        for hunk in self.hunks.iter().take(2000) {
            let y = place(hunk.after.start as usize);
            let h = (place(hunk.after.end as usize) - y).max(thick);
            let color = if hunk.after.is_empty() {
                theme.deleted
            } else if hunk.before.is_empty() {
                theme.added
            } else {
                theme.modified
            };
            ui.canvas
                .fill(Rect::new(area.right() - narrow, y, narrow, h), color);
        }

        if self.found.len() <= 5000 {
            let mut last = -1;

            for found in &self.found {
                let y = place(self.buffer.line_of(found.start));

                if y != last {
                    let color = with_alpha(theme.found_current, 255);
                    ui.canvas
                        .fill(Rect::new(area.right() - narrow * 3, y, narrow, thick), color);
                    last = y;
                }
            }
        }
    }
}

impl Scroll {
    /// Gliding over thousands of lines is slow and shows nothing, so only the last part is animated.
    fn skip_long_way(&mut self, far: f64) {
        let distance = self.target_y - self.y;

        if distance.abs() > far {
            self.y = self.target_y;
        }

        self.x = self.target_x;
    }
}

/// A part of a line on the screen, to fill the background of some of its text.
struct Marks<'a> {
    font: crate::text::Font,
    tab: f32,
    /// Where the part starts on the screen, and in its line.
    origin: f32,
    start: f32,
    row: Rect,
    text: &'a str,
    /// The bytes of the part in the file.
    whole: Range<usize>,
}

impl Marks<'_> {
    /// Fills the part of `range` that lies in here. `extra` is added when the range goes on after it.
    fn fill(&self, ui: &mut Ui, range: &Range<usize>, extra: f32, color: u32) {
        let whole = &self.whole;
        let from = range.start.max(whole.start);
        let to = range.end.min(whole.end);

        if from > to || range.start > whole.end || (from == to && range.end <= whole.end) {
            return;
        }

        let mut x = |at: usize| {
            let before = &self.text[..at - whole.start];
            self.origin + ui.text.width_from(self.font, before, self.start, self.tab)
        };
        let left = x(from).round() as i32;
        let right = x(to) + if range.end > whole.end { extra } else { 0.0 };
        let rect = Rect::new(left, self.row.y, right.round() as i32 - left, self.row.h);
        ui.canvas.fill(rect, color);
    }
}

/// The word at the caret or the selected text, to show where else it is.
struct SameWord {
    text: String,
    /// Where it is now, which needs no mark.
    own: Range<usize>,
    /// Only whole words count.
    whole: bool,
}

impl SameWord {
    fn places(&self, line: &str, start: usize) -> Vec<Range<usize>> {
        if line.len() > MAX_COLORED_LINE {
            return Vec::new();
        }

        let is_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');

        line.match_indices(&self.text)
            .map(|(at, _)| at..at + self.text.len())
            .filter(|at| {
                !self.whole
                    || !is_word(line[..at.start].chars().next_back())
                        && !is_word(line[at.end..].chars().next())
            })
            .map(|at| start + at.start..start + at.end)
            .filter(|at| *at != self.own)
            .collect()
    }
}
