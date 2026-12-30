//! The table view for CSV files and Excel sheets.

use super::chrome::wrap;
use super::{Cursor, Input, Mods, Scroll, Ui, chart};
use crate::app::{Action, ScrollId};
use crate::text::{Family, Font};
use kilat_core::buffer::Spot;
use kilat_core::canvas::{Rect, mix, rgb, with_alpha};
use kilat_core::office::sheet::{
    Cell, CellRange, CellStyle, ChartEnd, HAlign, Layout, RowBlock, SheetEvent, Value, Workbook,
};
use kilat_core::rows::{self, CellPos, Format, Row, RowFile};
use regex::Regex;
use std::cell::RefCell;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_ROWS: u64 = 1_048_576;
const MAX_COLUMNS: usize = 16_384;
/// More cells than this are not copied or cleared at once.
const MAX_COPY: u64 = 2_000_000;
const MAX_CLEAR: u64 = 100_000;
/// The most text that goes to or comes from the clipboard at once.
const MAX_CLIPBOARD: usize = 64 << 20;
/// How much of a cell is drawn: at least the 1,024 characters that Excel shows.
const MAX_SHOWN_BYTES: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GridMove {
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    RowStart,
    RowEnd,
    First,
    Last,
}

struct Book {
    workbook: Arc<Workbook>,
    sheet: usize,
    blocks: Vec<Arc<RowBlock>>,
    layout: Layout,
    merges: Vec<CellRange>,
    /// Rows that the sheet does not show, in order.
    hidden: Vec<u32>,
    charts: Vec<chart::ChartBox>,
    rows: u64,
    columns: usize,
    loading: bool,
    cancel: Arc<AtomicBool>,
}

enum Source {
    Rows(Arc<RowFile>),
    Book(Box<Book>),
}

/// A cell that the user is typing in. It is not part of the table before it is accepted.
struct Edit {
    cell: (u64, usize),
    input: Input,
    original: String,
}

/// A selection of whole rows or columns. More rows and wider ones may be found later.
#[derive(Clone, Copy)]
struct Whole {
    anchor: (u64, usize),
    caret: (u64, usize),
    rows: bool,
    columns: bool,
}

/// What stays the same when the file is indexed again: selection, scroll position, column widths.
pub struct Place {
    caret: (u64, usize),
    scroll: (f64, f64),
    widths: Vec<f32>,
}

/// The first and last row, and the first and last column.
type Selection = (u64, u64, usize, usize);

pub struct Grid {
    source: Source,
    /// The sum of the numbers in the selected cells. The window asks for it with every band, and
    /// adding up reads the rows from the disk.
    sum: RefCell<Option<(Selection, Option<String>)>>,
    pub scroll: Scroll,
    /// Column widths at 100% scale.
    widths: Vec<f32>,
    default_width: f32,
    /// Left edge of each column in pixels, and the right edge of the last one.
    edges: Vec<f64>,
    edges_scale: f32,
    caret: (u64, usize),
    anchor: (u64, usize),
    edit: Option<Edit>,
    /// The rows as they were before each step.
    undo: Vec<Vec<Row>>,
    redo: Vec<Vec<Row>>,
    /// Nothing changes while a save runs in the background.
    saving: bool,
    /// Something the user must know, until the window shows it.
    notice: Option<String>,
    /// Where to go when the scan has reached that place.
    place: Option<Place>,
    /// A line and a byte in it, as the project search counts them.
    wanted_line: Option<(usize, Spot)>,
    whole: Option<Whole>,
    /// How far the names of the sheets are scrolled, and whether the active one must be visible.
    sheets_x: i32,
    reveal_sheet: bool,
    reveal: bool,
    measured: bool,
    /// The part with the cells, without the headers.
    body: Rect,
    row_height: i32,
}

/// A cell that is about to be drawn.
struct Shown {
    column: usize,
    text: String,
    /// A number is never cut off, since it would look like another one.
    number: bool,
    right: bool,
    center: bool,
    style: Option<CellStyle>,
}

/// "A", "B", ... "Z", "AA", ...
pub fn column_name(mut column: usize) -> String {
    let mut name = Vec::new();

    loop {
        name.push(b'A' + (column % 26) as u8);

        if column < 26 {
            break;
        }

        column = column / 26 - 1;
    }

    name.reverse();

    String::from_utf8(name).unwrap()
}

fn looks_like_number(text: &str) -> bool {
    let text = text.trim();

    !text.is_empty()
        && text.len() < 32
        && text.bytes().any(|b| b.is_ascii_digit())
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b',' | b'-' | b'+' | b'%' | b'$' | b' '))
}

impl Grid {
    fn new(source: Source, default_width: f32) -> Self {
        Self {
            source,
            sum: RefCell::default(),
            scroll: Scroll::default(),
            widths: Vec::new(),
            default_width,
            edges: Vec::new(),
            edges_scale: 0.0,
            caret: (0, 0),
            anchor: (0, 0),
            edit: None,
            undo: Vec::new(),
            redo: Vec::new(),
            saving: false,
            notice: None,
            place: None,
            wanted_line: None,
            whole: None,
            sheets_x: 0,
            reveal_sheet: true,
            reveal: false,
            measured: false,
            body: Rect::default(),
            row_height: 1,
        }
    }

    pub fn rows(rows: Arc<RowFile>) -> Self {
        let width = if rows.format == Format::Lines {
            4000.0
        } else {
            110.0
        };

        Self::new(Source::Rows(rows), width)
    }

    pub fn workbook(workbook: Arc<Workbook>) -> Self {
        let sheet = workbook.sheets().iter().position(|s| !s.hidden).unwrap_or(0);

        Self::new(
            Source::Book(Box::new(Book {
                workbook,
                sheet,
                blocks: Vec::new(),
                layout: Layout::default(),
                merges: Vec::new(),
                hidden: Vec::new(),
                charts: Vec::new(),
                rows: 0,
                columns: 0,
                loading: false,
                cancel: Arc::default(),
            })),
            64.0,
        )
    }

    pub fn sheet(&self) -> usize {
        match &self.source {
            Source::Book(book) => book.sheet,
            Source::Rows(_) => 0,
        }
    }

    /// Clears the grid for another sheet; the caller then loads it in the background.
    pub fn start_sheet(&mut self, sheet: usize) -> Option<(Arc<Workbook>, Arc<AtomicBool>)> {
        let Source::Book(book) = &mut self.source else {
            return None;
        };

        self.sum.take();
        book.cancel.store(true, Ordering::Relaxed);
        book.cancel = Arc::default();
        book.sheet = sheet;
        self.reveal_sheet = true;
        book.blocks.clear();
        book.merges.clear();
        book.hidden.clear();
        book.charts.clear();
        book.layout = Layout::default();
        book.rows = 0;
        book.columns = 0;
        book.loading = true;
        let job = (book.workbook.clone(), book.cancel.clone());
        self.scroll.jump_to(0.0, 0.0);
        self.widths.clear();
        self.edges.clear();
        self.caret = (0, 0);
        self.anchor = (0, 0);

        Some(job)
    }

    /// Takes a loaded part of the current sheet.
    pub fn add(&mut self, event: SheetEvent) {
        self.sum.take();
        let Source::Book(book) = &mut self.source else {
            return;
        };

        match event {
            SheetEvent::Layout(layout) => {
                self.default_width = layout.default_width.max(8.0);
                self.widths = layout.widths();
                self.edges.clear();
                book.layout = layout;
                self.leave_hidden();
            }
            SheetEvent::Rows(block) => {
                let (_, last) = block.rows();
                let columns = book.columns.max(block.columns());

                if columns != book.columns {
                    book.columns = columns;
                    self.edges.clear();
                }

                book.rows = book.rows.max(last as u64 + 1);
                book.blocks.push(Arc::new(block));
            }
            SheetEvent::Merges(merges) => book.merges = merges,
            SheetEvent::HiddenRows(rows) => {
                book.hidden.extend(rows);
                book.hidden.sort_unstable();
                book.hidden.dedup();
                self.leave_hidden();
            }
            SheetEvent::Charts(charts) => {
                book.charts = charts.into_iter().map(chart::ChartBox::new).collect();
                self.edges.clear();
            }
        }
    }

    pub fn sheet_done(&mut self) {
        if let Source::Book(book) = &mut self.source {
            book.loading = false;
        }
    }

    pub fn is_loading(&self) -> bool {
        match &self.source {
            Source::Rows(rows) => rows.is_scanning(),
            Source::Book(book) => book.loading,
        }
    }

    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }

    /// Stops background work for a closed tab.
    pub fn cancel(&self) {
        match &self.source {
            Source::Rows(rows) => rows.cancel(),
            Source::Book(book) => book.cancel.store(true, Ordering::Relaxed),
        }
    }

    pub fn place(&self) -> Place {
        Place {
            caret: self.caret,
            scroll: (self.scroll.x, self.scroll.y),
            widths: self.widths.clone(),
        }
    }

    /// Goes back to a place after the file was read again, as soon as its rows are known.
    pub fn restore_place(&mut self, place: Place) {
        self.widths = place.widths.clone();
        self.measured = true;
        self.place = Some(place);
    }

    /// Goes to a place in the text of the file, as soon as its row is known.
    pub fn go_to(&mut self, line: usize, spot: Spot) {
        self.wanted_line = Some((line, spot));
    }

    fn go_to_wanted_place(&mut self) {
        let Source::Rows(rows) = &self.source else {
            return;
        };

        let (count, scanning) = (rows.rows(), rows.is_scanning());
        let is_known = |row: u64| row < count || !scanning;

        // A row has at least one line, so this row is enough.
        if let Some((line, spot)) = self.wanted_line.take_if(|w| is_known(w.0 as u64))
            && let Some(cell) = rows.cell_at_line(line, &spot)
        {
            self.select(cell.row, cell.column);
        }

        let view = self.scroll.view().h as f64;
        let bottom = |p: &Place| {
            p.caret
                .0
                .max(((p.scroll.1 + view) / self.row_height as f64) as u64)
        };

        if let Some(place) = self.place.take_if(|p| is_known(bottom(p))) {
            self.select(place.caret.0, place.caret.1);
            self.reveal = false;
            self.scroll.jump_to(place.scroll.0, place.scroll.1);
        }
    }

    fn row_count(&self) -> u64 {
        match &self.source {
            Source::Rows(rows) => rows.rows(),
            Source::Book(book) => {
                let charts = book.charts.iter().map(|c| match c.to {
                    ChartEnd::Cell(to) => to.row as u64 + 2,
                    ChartEnd::Size(_, h) => c.from.row as u64 + (h / 15.0) as u64 + 2,
                });

                // A sheet goes on below its content, as in Excel.
                (book.rows.max(charts.max().unwrap_or(0)) + 30).min(MAX_ROWS)
            }
        }
    }

    pub fn column_count(&self) -> usize {
        match &self.source {
            Source::Rows(rows) => rows.columns(),
            Source::Book(book) => {
                let charts = book.charts.iter().map(|c| match c.to {
                    ChartEnd::Cell(to) => to.col as usize + 2,
                    ChartEnd::Size(w, _) => c.from.col as usize + (w / 64.0) as usize + 2,
                });

                (book.columns.max(charts.max().unwrap_or(0)) + 5).clamp(26, MAX_COLUMNS)
            }
        }
    }

    fn is_lines(&self) -> bool {
        matches!(&self.source, Source::Rows(r) if r.format == Format::Lines)
    }

    /// A search has to wait for the rest of the sheet. In a CSV or text file, it waits by itself.
    pub fn is_sheet_loading(&self) -> bool {
        matches!(self.source, Source::Book(_)) && self.is_loading()
    }

    pub fn is_workbook(&self) -> bool {
        matches!(self.source, Source::Book(_))
    }

    pub fn is_editable(&self) -> bool {
        matches!(&self.source, Source::Rows(r) if r.format != Format::Lines)
    }

    pub fn is_dirty(&self) -> bool {
        let typed = self.edit.as_ref().is_some_and(|e| e.input.text != e.original);

        typed || matches!(&self.source, Source::Rows(r) if r.is_edited())
    }

    pub fn is_saving(&self) -> bool {
        self.saving
    }

    /// False when the unchanged rows are lost, so that no complete table can be written.
    pub fn is_intact(&self) -> bool {
        matches!(&self.source, Source::Rows(r) if r.is_intact())
    }

    /// The rows to save. Until `saved`, nothing can change them.
    pub fn start_save(&mut self) -> Option<Arc<RowFile>> {
        let Source::Rows(rows) = &self.source else {
            return None;
        };

        let rows = rows.clone();

        if self.saving || !self.accept_edit() {
            return None;
        }

        self.saving = true;

        Some(rows)
    }

    /// Ends a save. `new` is the written file, or None when the save failed.
    pub fn saved(&mut self, new: Option<RowFile>) {
        self.saving = false;

        if let Some(new) = new {
            self.source = Source::Rows(Arc::new(new));
        }
    }

    /// All unsaved rows with their numbers, as CSV, for the recovery after a crash.
    pub fn unsaved_rows(&self) -> String {
        let mut rows = match &self.source {
            Source::Rows(rows) => rows.edited_rows(),
            Source::Book(_) => Vec::new(),
        };

        if let (Some(edit), Source::Rows(file)) = (&self.edit, &self.source) {
            let (row, column) = edit.cell;
            // The typed text at its place in the row. The other cells stay empty when the row cannot
            // be read.
            let mut cells = file.row(row).unwrap_or_default();
            cells.resize(cells.len().max(column + 1), String::new());
            cells[column] = edit.input.text.clone();
            rows.retain(|r| r.0 != row);
            rows.push((row, cells));
        }

        let mut text = "Row,Cells\r\n".to_owned();

        for (row, cells) in rows {
            text.push_str(&(row + 1).to_string());

            for cell in cells {
                text.push_str(&format!(",\"{}\"", cell.replace('"', "\"\"")));
            }

            text.push_str("\r\n");
        }

        text
    }

    /// The full text of a cell.
    fn cell_text(&self, row: u64, column: usize) -> String {
        match &self.source {
            Source::Rows(rows) => rows.cell(row, column),
            Source::Book(book) => book
                .block(row)
                .and_then(|b| book.workbook.cell(b, row as u32, column as u16))
                .map(|c| book.workbook.format(&c))
                .unwrap_or_default(),
        }
    }

    pub fn status(&self) -> Vec<String> {
        let mut parts = Vec::new();

        match &self.source {
            Source::Rows(rows) => {
                let Format::Csv { delimiter } = rows.format else {
                    return vec![
                        format!("{} lines, read-only", group(rows.rows())),
                        loading(rows.progress()),
                        rows.problem().unwrap_or_default(),
                    ];
                };

                let name = match delimiter {
                    b'\t' => "Tab",
                    b';' => "Semicolon",
                    b'|' => "Pipe",
                    _ => "Comma",
                };
                parts.push(name.to_owned());
                parts.push(format!("{} rows, {} columns", group(rows.rows()), rows.columns()));
                parts.push(loading(rows.progress()));
                parts.extend(rows.problem());
            }
            Source::Book(book) => {
                parts.push("Read-only".to_owned());
                parts.push(format!("{} rows, {} columns", group(book.rows), book.columns));
                parts.extend(book.workbook.warning().map(str::to_owned));

                if book.loading {
                    parts.push("Loading…".to_owned());
                }
            }
        }

        if let Some(sum) = self.selection_sum() {
            parts.push(sum);
        }

        parts.retain(|p| !p.is_empty());

        parts
    }

    fn selection(&self) -> Selection {
        let (a, b) = (self.anchor, self.caret);

        (a.0.min(b.0), a.0.max(b.0), a.1.min(b.1), a.1.max(b.1))
    }

    /// Sum and count of the selected numbers.
    fn selection_sum(&self) -> Option<String> {
        let selection = self.selection();

        if let Some((_, sum)) = self.sum.borrow().as_ref().filter(|s| s.0 == selection) {
            return sum.clone();
        }

        let sum = self.add_up(selection);
        *self.sum.borrow_mut() = Some((selection, sum.clone()));

        sum
    }

    fn add_up(&self, (top, bottom, left, right): Selection) -> Option<String> {
        let cells = (bottom - top + 1) * (right - left + 1) as u64;

        if !(2..=20_000).contains(&cells) {
            return None;
        }

        let (mut sum, mut count) = (0.0, 0);

        for row in top..=bottom {
            let mut add = |column: usize, number: Option<f64>| {
                if let Some(number) = number.filter(|_| (left..=right).contains(&column)) {
                    sum += number;
                    count += 1;
                }
            };

            match &self.source {
                Source::Rows(rows) => rows.for_each_cell(row, |c, text| add(c, text.trim().parse().ok())),
                Source::Book(book) => {
                    if let Some(block) = book.block(row) {
                        book.workbook.for_each_cell(block, row as u32, &mut |c, cell| {
                            add(
                                c as usize,
                                if let Value::Number(n) = cell.value {
                                    Some(n)
                                } else {
                                    None
                                },
                            )
                        });
                    }
                }
            }
        }

        (count > 1).then(|| format!("Sum {}   Count {count}", trim_number(sum)))
    }

    // ---- Selection and editing

    /// Stays where it is when the open cell cannot be accepted.
    pub fn select(&mut self, row: u64, column: usize) {
        if !self.accept_edit() {
            return;
        }

        self.place = None;
        self.caret = (row.min(self.row_count().saturating_sub(1)), column);
        self.anchor = self.caret;
        self.reveal = true;
    }

    pub fn select_all(&mut self) {
        self.anchor = (0, 0);
        self.caret = (
            self.row_count().saturating_sub(1),
            self.column_count().saturating_sub(1),
        );
        self.whole = Some(Whole {
            anchor: self.anchor,
            caret: self.caret,
            rows: true,
            columns: true,
        });
    }

    fn hidden_rows(&self) -> &[u32] {
        match &self.source {
            Source::Book(book) => &book.hidden,
            Source::Rows(_) => &[],
        }
    }

    /// How many of the rows above this one are shown.
    fn shown_before(&self, row: u64) -> u64 {
        shown_before(self.hidden_rows(), row)
    }

    /// The row that has this many shown rows above it.
    fn shown_row(&self, place: u64) -> u64 {
        shown_row(self.hidden_rows(), place)
    }

    fn is_column_hidden(&self, column: usize) -> bool {
        self.widths.get(column).copied().unwrap_or(self.default_width) == 0.0
    }

    /// Moves the caret off a cell that the sheet hides, so that the value bar does not show it.
    fn leave_hidden(&mut self) {
        let (row, column) = self.caret;
        let shown = (column..self.column_count()).find(|c| !self.is_column_hidden(*c));
        let cell = (self.shown_row(self.shown_before(row)), shown.unwrap_or(column));

        if self.anchor == self.caret {
            self.caret = cell;
            self.anchor = cell;
        }
    }

    pub fn step(&mut self, motion: GridMove, extend: bool) {
        self.place = None;
        let (rows, columns) = (self.row_count().max(1), self.column_count().max(1));
        let page = (self.body.h / self.row_height).max(2) as u64 - 1;
        let (row, column) = self.caret;
        // A merged cell is left at its far side.
        let (far_row, far_column) = self
            .merge_at(self.caret)
            .map_or(self.caret, |m| (m.last_row as u64, m.last_col as usize));
        let last_row = match &self.source {
            Source::Book(book) => book.rows.max(1) - 1,
            Source::Rows(_) => rows - 1,
        };
        // Hidden rows and columns are passed over.
        let shown = |c: &usize| !self.is_column_hidden(*c);
        let place = self.shown_before(row);
        let last_place = self.shown_before(rows).saturating_sub(1);
        let below = |place: u64| self.shown_row(place.min(last_place));
        self.caret = match motion {
            GridMove::Left => (row, (0..column).rev().find(shown).unwrap_or(column)),
            GridMove::Right => (row, (far_column + 1..columns).find(shown).unwrap_or(column)),
            GridMove::Up => (self.shown_row(place.saturating_sub(1)), column),
            GridMove::Down => (below(self.shown_before(far_row + 1)), column),
            GridMove::PageUp => (self.shown_row(place.saturating_sub(page)), column),
            GridMove::PageDown => (below(place + page), column),
            GridMove::RowStart => (row, (0..columns).find(shown).unwrap_or(column)),
            GridMove::RowEnd => (row, (0..columns).rfind(shown).unwrap_or(column)),
            GridMove::First => (self.shown_row(0), column),
            GridMove::Last => (
                self.shown_row(self.shown_before(last_row + 1).saturating_sub(1)),
                column,
            ),
        };

        if !extend {
            self.caret = self.first_of_merge(self.caret);
            self.anchor = self.caret;
        }

        self.reveal = true;
    }

    fn merge_at(&self, (row, column): (u64, usize)) -> Option<CellRange> {
        let Source::Book(book) = &self.source else {
            return None;
        };

        book.merges
            .iter()
            .find(|m| {
                (m.first_row as u64..=m.last_row as u64).contains(&row)
                    && (m.first_col as usize..=m.last_col as usize).contains(&column)
            })
            .copied()
    }

    fn first_of_merge(&self, cell: (u64, usize)) -> (u64, usize) {
        self.merge_at(cell)
            .map_or(cell, |m| (m.first_row as u64, m.first_col as usize))
    }

    /// The selected cells for the clipboard. None when they cannot be copied completely.
    pub fn copy(&mut self) -> Option<String> {
        let (top, mut bottom, left, right) = self.selection();
        let whole = self
            .whole
            .filter(|w| (w.anchor, w.caret) == (self.anchor, self.caret));

        if whole.is_some_and(|w| w.columns) {
            if self.is_loading() {
                self.notice = Some("The table is still loading. Copy it again when it is done.".to_owned());
                return None;
            }

            bottom = self.row_count().saturating_sub(1);
        }

        let too_large = "This is too much for the clipboard, so nothing was copied.";

        if (bottom - top + 1).saturating_mul((right - left + 1) as u64) > MAX_COPY {
            self.notice = Some(too_large.to_owned());
            return None;
        }

        let mut text = String::new();

        for row in top..=bottom {
            if row > top {
                text.push_str("\r\n");
            }

            let mut cells = match self.checked_row(row) {
                Ok(cells) => cells,
                Err(error) => {
                    self.notice = Some(format!("Nothing was copied. {error}"));
                    return None;
                }
            };
            let end = if whole.is_some_and(|w| w.rows) {
                cells.len().max(right + 1)
            } else {
                right + 1
            };
            cells.resize(end, String::new());

            for (i, cell) in cells[left..].iter().enumerate() {
                if i > 0 {
                    text.push('\t');
                }

                // As Excel does it, so that `paste` and other programs find the same cells again.
                if cell.starts_with('"') || cell.contains(['\t', '\n', '\r']) {
                    text.push_str(&format!("\"{}\"", cell.replace('"', "\"\"")));
                } else {
                    text.push_str(cell);
                }
            }

            if text.len() > MAX_CLIPBOARD {
                self.notice = Some(too_large.to_owned());
                return None;
            }

            // An empty last row needs a line end, or it would not count.
            if row == bottom && left == right && cells[left].is_empty() {
                text.push_str("\r\n");
            }
        }

        Some(text)
    }

    /// All cells of a row, or an error when they are not known completely.
    fn checked_row(&self, row: u64) -> io::Result<Vec<String>> {
        if let Source::Rows(rows) = &self.source {
            return if row < rows.rows() {
                rows.row(row)
            } else {
                Ok(Vec::new())
            };
        }

        let mut cells = Vec::new();
        // Many cells of a workbook can share one long text.
        let mut size = 0;

        if let Source::Book(book) = &self.source
            && let Some(block) = book.block(row)
        {
            book.workbook
                .for_each_cell(block, row as u32, &mut |column, cell| {
                    let text = book.workbook.format(&cell);
                    size += text.len();

                    if size <= MAX_CLIPBOARD {
                        cells.resize(cells.len().max(column as usize + 1), String::new());
                        cells[column as usize] = text;
                    }
                });
        }

        if size > MAX_CLIPBOARD {
            return Err(io::Error::other("A row has too much text."));
        }

        Ok(cells)
    }

    pub fn input(&mut self) -> Option<&mut Input> {
        self.edit.as_mut().map(|e| &mut e.input)
    }

    fn can_edit(&mut self) -> bool {
        if self.saving {
            self.notice = Some("Wait until the file is saved.".to_owned());
        }

        self.is_editable() && !self.saving
    }

    /// Starts to edit the selected cell. Typed text replaces the old one.
    pub fn start_edit(&mut self, typed: Option<&str>) {
        if !self.can_edit() || self.row_count() == 0 {
            return;
        }

        let original = match self.checked_row(self.caret.0) {
            Ok(cells) => cells.into_iter().nth(self.caret.1).unwrap_or_default(),
            Err(error) => {
                self.notice = Some(error.to_string());
                return;
            }
        };
        let mut input = Input::new(typed.unwrap_or(&original));
        input.keep_lines = true;
        input.move_to_end();
        self.anchor = self.caret;
        self.edit = Some(Edit {
            cell: self.caret,
            input,
            original,
        });
        self.reveal = true;
    }

    pub fn cancel_edit(&mut self) {
        self.edit = None;
    }

    /// Takes over the text of the open cell. False when that is not possible; the cell stays open.
    pub fn accept_edit(&mut self) -> bool {
        let Some(edit) = &self.edit else {
            return true;
        };

        let (row, column) = edit.cell;

        if edit.input.text != edit.original && !self.set_cells(vec![(row, column, edit.input.text.clone())]) {
            return false;
        }

        self.edit = None;

        true
    }

    /// Enter: takes over the edited text and goes down, or starts to edit.
    pub fn enter(&mut self, up: bool) {
        if self.edit.is_some() || !self.is_editable() {
            if self.accept_edit() {
                self.step(if up { GridMove::Up } else { GridMove::Down }, false);
            }
        } else {
            self.start_edit(None);
        }
    }

    fn set_cells(&mut self, cells: Vec<(u64, usize, String)>) -> bool {
        let Source::Rows(rows) = &self.source else {
            return false;
        };

        match rows.set_cells(cells) {
            Ok(old) => {
                self.sum.take();
                self.undo.push(old);
                self.redo.clear();
                true
            }
            Err(error) => {
                self.notice = Some(error.to_string());
                false
            }
        }
    }

    pub fn clear_cells(&mut self) {
        if !self.can_edit() {
            return;
        }

        let (top, bottom, left, right) = self.selection();

        if (bottom - top + 1) * (right - left + 1) as u64 > MAX_CLEAR {
            self.notice = Some(format!(
                "At most {} cells can be cleared at once.",
                group(MAX_CLEAR)
            ));
            return;
        }

        let mut cells = Vec::new();

        for row in top..=bottom {
            let texts = match self.checked_row(row) {
                Ok(texts) => texts,
                Err(error) => {
                    self.notice = Some(format!("Nothing was cleared. {error}"));
                    return;
                }
            };

            for (column, text) in texts.iter().enumerate().take(right + 1).skip(left) {
                if !text.is_empty() {
                    cells.push((row, column, String::new()));
                }
            }
        }

        if !cells.is_empty() {
            self.set_cells(cells);
        }
    }

    pub fn paste(&mut self, text: &str) {
        if !self.can_edit() || text.is_empty() {
            return;
        }

        if text.len() > MAX_CLIPBOARD {
            self.notice = Some("This is too much text to paste into a table.".to_owned());
            return;
        }

        let (top, _, left, _) = self.selection();
        let room = self.row_count() - top;
        let table = rows::parse_table(text);
        let left_out = (table.len() as u64).saturating_sub(room);
        let cells = table
            .into_iter()
            .take(room as usize)
            .enumerate()
            .flat_map(|(i, row)| {
                let cells = row.into_iter().enumerate();
                cells.map(move |(j, cell)| (top + i as u64, left + j, cell))
            })
            .collect();

        if self.set_cells(cells) && left_out > 0 {
            self.notice = Some(format!("{} rows did not fit below.", group(left_out)));
        }
    }

    pub fn undo(&mut self) {
        if let Some(rows) = self.undo.pop() {
            match self.restore(&rows) {
                Some(old) => self.redo.push(old),
                None => self.undo.push(rows),
            }
        }
    }

    pub fn redo(&mut self) {
        if let Some(rows) = self.redo.pop() {
            match self.restore(&rows) {
                Some(old) => self.undo.push(old),
                None => self.redo.push(rows),
            }
        }
    }

    fn restore(&mut self, group: &[Row]) -> Option<Vec<Row>> {
        if !self.can_edit() {
            return None;
        }

        let Source::Rows(rows) = &self.source else {
            return None;
        };

        match rows.set_rows(group.to_vec()) {
            Ok(old) => {
                self.sum.take();
                self.caret.0 = group.first()?.0;
                self.anchor = self.caret;
                self.reveal = true;

                Some(old)
            }
            Err(error) => {
                self.notice = Some(error.to_string());
                None
            }
        }
    }

    /// The search for the next match, to run on another thread.
    #[allow(clippy::type_complexity)]
    pub fn finder(
        &self,
        pattern: Regex,
        forward: bool,
    ) -> Box<dyn FnOnce(&AtomicBool) -> io::Result<Option<CellPos>> + Send> {
        let from = CellPos {
            row: self.caret.0,
            column: self.caret.1,
        };

        match &self.source {
            Source::Rows(rows) => {
                let rows = rows.clone();
                Box::new(move |cancel| rows.find(&pattern, from, forward, cancel))
            }
            Source::Book(book) => {
                let (workbook, blocks) = (book.workbook.clone(), book.blocks.clone());
                let rows = book.hidden.clone();
                let columns: Vec<bool> = (0..self.column_count())
                    .map(|c| self.is_column_hidden(c))
                    .collect();
                let is_hidden = move |row: u32, column: usize| {
                    rows.binary_search(&row).is_ok() || columns.get(column) == Some(&true)
                };
                Box::new(move |cancel| {
                    Ok(find_in_blocks(
                        &workbook, &blocks, &is_hidden, &pattern, from, forward, cancel,
                    ))
                })
            }
        }
    }

    // ---- Mouse

    fn cell_at(&self, x: i32, y: i32) -> (u64, usize) {
        let (frozen_rows, frozen_columns) = self.frozen();
        let frozen_h = self.shown_before(frozen_rows) as i32 * self.row_height;
        let frozen_w = self.edge(frozen_columns);
        let (dx, dy) = ((x - self.body.x) as f64, y - self.body.y);
        let at_x = if dx < frozen_w { dx } else { dx + self.scroll.x };
        let at_y = if dy < frozen_h {
            dy as f64
        } else {
            dy as f64 + self.scroll.y
        };
        let column = self.edges.partition_point(|e| *e <= at_x.max(0.0)).max(1) - 1;
        let row = self.shown_row((at_y.max(0.0) / self.row_height as f64) as u64);

        (
            row.min(self.row_count().saturating_sub(1)),
            column.min(self.column_count().saturating_sub(1)),
        )
    }

    /// Selects the cell under the mouse, unless it is selected or edited already. False when the open
    /// cell cannot be accepted.
    pub fn right_click(&mut self, ui: &mut Ui, x: i32, y: i32) -> bool {
        let cell = self.cell_at(x, y);

        if let Some(edit) = &self.edit
            && edit.cell == cell
        {
            return true;
        }

        let (top, bottom, left, right) = self.selection();
        let is_selected = (top..=bottom).contains(&cell.0) && (left..=right).contains(&cell.1);

        if !is_selected || self.edit.is_some() {
            self.mouse_down(ui, x, y, 1, Mods::default());
        }

        self.edit.is_none()
    }

    pub fn mouse_down(&mut self, _ui: &mut Ui, x: i32, y: i32, clicks: u32, mods: Mods) {
        let cell = self.cell_at(x, y);

        // A second click into the cell that is being edited must not end the edit.
        if self.edit.as_ref().is_some_and(|e| e.cell == cell) || !self.accept_edit() {
            return;
        }

        self.place = None;

        if y < self.body.y && x >= self.body.x {
            self.anchor = (0, cell.1);
            self.caret = (self.row_count().saturating_sub(1), cell.1);
            self.whole = Some(Whole {
                anchor: self.anchor,
                caret: self.caret,
                rows: false,
                columns: true,
            });
            return;
        }

        if x < self.body.x {
            self.anchor = (cell.0, 0);
            self.caret = (cell.0, self.column_count().saturating_sub(1));
            self.whole = Some(Whole {
                anchor: self.anchor,
                caret: self.caret,
                rows: true,
                columns: false,
            });
            return;
        }

        self.caret = cell;

        if !mods.shift {
            self.caret = self.first_of_merge(cell);
            self.anchor = self.caret;
        }

        if clicks == 2 {
            self.start_edit(None);
        }
    }

    pub fn mouse_drag(&mut self, _ui: &mut Ui, x: i32, y: i32) {
        if self.edit.is_none() && self.body.contains(x.max(self.body.x), y.max(self.body.y)) {
            self.caret = self.cell_at(x, y);
        }
    }

    pub fn mouse_up(&mut self) {}

    pub fn resize_column(&mut self, ui: &Ui, column: usize, delta: i32) {
        if self.widths.len() <= column {
            self.widths.resize(column + 1, self.default_width);
        }

        self.widths[column] = (self.widths[column] + delta as f32 / ui.scale).clamp(12.0, 4000.0);
        self.edges.clear();
    }

    // ---- Drawing

    /// How many rows and columns stay in place. A frozen part that is too large for the window
    /// leaves a third of it to scroll the rest.
    fn frozen(&self) -> (u64, usize) {
        match &self.source {
            Source::Rows(rows) => ((rows.format != Format::Lines && rows.rows() > 1) as u64, 0),
            Source::Book(book) => {
                let (w, h) = (self.body.w * 2 / 3, self.body.h * 2 / 3);
                let rows = self.shown_row((h / self.row_height.max(1)) as u64);
                let columns = self.edges.partition_point(|e| *e <= w as f64).max(1) - 1;

                (
                    rows.min(book.layout.frozen_rows as u64),
                    columns.min(book.layout.frozen_cols as usize),
                )
            }
        }
    }

    fn edge(&self, column: usize) -> f64 {
        self.edges
            .get(column)
            .or(self.edges.last())
            .copied()
            .unwrap_or(0.0)
    }

    fn update_edges(&mut self, scale: f32) {
        let count = self.column_count();

        if self.edges.len() == count + 1 && self.edges_scale == scale {
            return;
        }

        self.edges_scale = scale;
        self.edges.clear();
        self.edges.push(0.0);
        let mut x = 0.0;

        for column in 0..count {
            let width = self.widths.get(column).copied().unwrap_or(self.default_width);
            x += (width * scale).round() as f64;
            self.edges.push(x);
        }
    }

    /// Sets the widths of CSV columns after their first rows.
    fn measure(&mut self, ui: &mut Ui, font: Font) {
        let Source::Rows(rows) = &self.source else {
            return;
        };

        if self.measured || rows.rows() == 0 || rows.format == Format::Lines {
            return;
        }

        self.measured = true;
        let mut widths = Vec::new();

        for row in 0..rows.rows().min(100) {
            rows.for_each_cell(row, |column, text| {
                if widths.len() <= column {
                    widths.resize(column + 1, 56.0f32);
                }

                let line = text.lines().next().unwrap_or("");
                let short = &line[..line.floor_char_boundary(80)];
                widths[column] = widths[column].max(ui.text.width(font, short) / ui.scale + 20.0);
            });
        }

        self.widths = widths.into_iter().map(|w| w.min(360.0)).collect();
        self.edges.clear();
    }

    pub fn draw(&mut self, ui: &mut Ui, area: Rect, focused: bool) {
        let theme = ui.theme;
        let mut area = area;

        if !self.is_lines() {
            let bar = area.cut_top(ui.px(30.0));
            self.draw_value_bar(ui, bar);
        }

        if let Source::Book(_) = self.source {
            let tabs = area.cut_bottom(ui.px(30.0));
            self.draw_sheets(ui, tabs);
        }

        let font = if self.is_lines() {
            ui.code_font()
        } else {
            ui.font()
        };
        self.measure(ui, font);
        self.row_height = match &self.source {
            Source::Rows(_) => ui.px(24.0),
            Source::Book(book) => ui.px(book.layout.default_height.clamp(18.0, 60.0)),
        };
        self.go_to_wanted_place();
        self.update_edges(ui.scale);
        let small = ui.small_font();
        let digits = group(self.row_count()).len();
        let header_w = (ui.text.width(small, "0") * digits as f32) as i32 + ui.px(20.0);
        let header_h = if self.is_lines() { 0 } else { ui.px(24.0) };
        let mut body = area;
        let top = body.cut_top(header_h);
        let left = body.cut_left(header_w);
        self.body = body;
        let shown_rows = self.shown_before(self.row_count());
        let content_h = shown_rows as f64 * self.row_height as f64 + ui.px(16.0) as f64;
        self.scroll
            .set_size(body, self.edge(usize::MAX) + ui.px(16.0) as f64, content_h);

        if std::mem::take(&mut self.reveal) {
            self.reveal_caret();
        }

        ui.animating |= self.scroll.tick(ui.now);
        ui.canvas.fill(area, theme.editor);
        ui.hit(area, Action::View, Cursor::Arrow);

        let (frozen_rows, frozen_columns) = self.frozen();
        let frozen_h = (self.shown_before(frozen_rows) as i32 * self.row_height).min(body.h);
        let frozen_w = (self.edge(frozen_columns) as i32).min(body.w);
        let mut main = body;
        let mut above = main.cut_top(frozen_h);
        let beside = main.cut_left(frozen_w);
        let corner = above.cut_left(frozen_w);
        self.draw_cells(ui, main, font, (true, true));

        if frozen_h > 0 {
            self.draw_cells(ui, above, font, (true, false));
        }

        if frozen_w > 0 {
            self.draw_cells(ui, beside, font, (false, true));
            self.draw_cells(ui, corner, font, (false, false));
        }

        self.draw_charts(
            ui,
            [
                (main, (true, true)),
                (above, (true, false)),
                (beside, (false, true)),
                (corner, (false, false)),
            ],
        );

        let line = mix(theme.border, theme.muted, 110);

        if frozen_h > 0 {
            ui.canvas
                .fill(Rect::new(body.x, body.y + frozen_h - 1, body.w, 1), line);
        }

        if frozen_w > 0 {
            ui.canvas
                .fill(Rect::new(body.x + frozen_w - 1, body.y, 1, body.h), line);
        }

        self.draw_headers(ui, top, left, small);
        self.draw_edit(ui, focused);
        self.scroll
            .draw_bars(ui, |v| Action::Scrollbar(ScrollId::View, v));

        if let Source::Rows(rows) = &self.source
            && rows.is_scanning()
        {
            let width = (area.w as f32 * rows.progress()) as i32;
            ui.canvas.fill(
                Rect::new(area.x, area.bottom() - ui.px(2.0), width, ui.px(2.0)),
                theme.accent,
            );
        }
    }

    fn reveal_caret(&mut self) {
        let (row, column) = self.caret;
        let (frozen_rows, frozen_columns) = self.frozen();
        let height = self.row_height as f64;
        let y = self.shown_before(row) as f64 * height;

        // The frozen part covers the top left, so a cell must clear it to be visible.
        if row >= frozen_rows {
            let frozen_h = self.shown_before(frozen_rows) as f64 * height;
            self.scroll.reveal_y(y - frozen_h, y + height * 1.7, 0.0);
        }

        if column >= frozen_columns {
            self.scroll.reveal_x(
                self.edge(column) - self.edge(frozen_columns),
                self.edge(column + 1),
                12.0,
            );
        }
    }

    /// Draws the cells of one pane. `scrolls` tells whether it moves sideways and up or down.
    fn draw_cells(&mut self, ui: &mut Ui, pane: Rect, font: Font, scrolls: (bool, bool)) {
        if pane.is_empty() || pane.intersect(ui.canvas.clip()).is_empty() {
            return;
        }

        let theme = ui.theme;
        let old = ui.canvas.push_clip(pane);
        ui.canvas.fill(pane, theme.editor);
        let (scroll_x, scroll_y) = (
            if scrolls.0 { self.scroll.x } else { 0.0 },
            if scrolls.1 { self.scroll.y } else { 0.0 },
        );
        let height = self.row_height;
        let left = (pane.x - self.body.x) as f64 + scroll_x;
        let top = (pane.y - self.body.y) as f64 + scroll_y;
        let columns = self.column_count();
        let first_column = self.edges.partition_point(|e| *e <= left).max(1) - 1;
        let last_column = self
            .edges
            .partition_point(|e| *e < left + pane.w as f64)
            .min(columns);
        let first_place = (top / height as f64) as u64;
        let last_place =
            (((top + pane.h as f64) / height as f64) as u64 + 1).min(self.shown_before(self.row_count()));
        let (first_row, last_row) = (self.shown_row(first_place), self.shown_row(last_place));
        let edges = std::mem::take(&mut self.edges);
        let x_of = |c: usize| {
            self.body.x + (edges.get(c).or(edges.last()).copied().unwrap_or(0.0) - scroll_x) as i32
        };
        let y_of =
            |r: u64| self.body.y + (self.shown_before(r) as f64 * height as f64 - scroll_y).round() as i32;
        let (sel_top, sel_bottom, sel_left, sel_right) = self.selection();
        let grid_line = mix(theme.editor, theme.border, 200);
        let gridlines = match &self.source {
            Source::Rows(rows) => rows.format != Format::Lines,
            Source::Book(book) => !book.layout.hide_gridlines,
        };
        let merges: Vec<CellRange> = match &self.source {
            Source::Book(book) => book
                .merges
                .iter()
                .filter(|m| {
                    (m.last_row as u64) >= first_row
                        && (m.first_row as u64) < last_row
                        && m.last_col as usize >= first_column
                        && (m.first_col as usize) < last_column
                })
                .copied()
                .collect(),
            Source::Rows(_) => Vec::new(),
        };
        let mut shown = Vec::new();

        if gridlines {
            for column in first_column..last_column {
                ui.canvas
                    .fill(Rect::new(x_of(column + 1) - 1, pane.y, 1, pane.h), grid_line);
            }
        }

        for row in (first_place..last_place).map(|place| self.shown_row(place)) {
            let y = y_of(row);
            let line = Rect::new(pane.x, y, pane.w, height);

            if line.intersect(ui.canvas.clip()).is_empty() {
                continue;
            }

            if gridlines {
                ui.canvas
                    .fill(Rect::new(pane.x, y + height - 1, pane.w, 1), grid_line);
            }

            self.collect(row, first_column, last_column, &mut shown);
            let merged: Vec<(u16, u16)> = merges
                .iter()
                .filter(|m| (m.first_row as u64..=m.last_row as u64).contains(&row))
                .map(|m| (m.first_col, m.last_col))
                .collect();

            // Fills first, because long text may run over the next cells.
            for cell in &shown {
                if let Some(fill) = cell.style.and_then(|s| s.fill) {
                    let rect = Rect::new(
                        x_of(cell.column),
                        y,
                        x_of(cell.column + 1) - x_of(cell.column),
                        height,
                    );
                    ui.canvas.fill(rect, rgb(fill));
                }
            }

            if (sel_top..=sel_bottom).contains(&row) && self.anchor != self.caret {
                let from = x_of(sel_left);
                ui.canvas.fill(
                    Rect::new(from, y, x_of(sel_right + 1) - from, height),
                    with_alpha(theme.accent, 45),
                );
            }

            for (i, cell) in shown.iter().enumerate() {
                // A hidden column shows nothing, not even text that is longer than the cell.
                if x_of(cell.column + 1) == x_of(cell.column) {
                    continue;
                }

                if merged
                    .iter()
                    .any(|&(from, to)| (from as usize..=to as usize).contains(&cell.column))
                {
                    continue;
                }

                let mut rect = Rect::new(
                    x_of(cell.column),
                    y,
                    x_of(cell.column + 1) - x_of(cell.column),
                    height,
                );

                // Text runs on over empty cells, numbers never do.
                if !cell.right && !cell.center && !cell.number && matches!(self.source, Source::Book(_)) {
                    let next = shown[i + 1..]
                        .iter()
                        .find(|c| !c.text.is_empty())
                        .map_or(last_column, |c| c.column);
                    rect.w = x_of(next) - rect.x;
                }

                draw_cell(ui, font, rect, cell, 1);
            }
        }

        for merge in &merges {
            let (x, y) = (x_of(merge.first_col as usize), y_of(merge.first_row as u64));
            let rect = Rect::new(
                x,
                y,
                x_of(merge.last_col as usize + 1) - x - 1,
                y_of(merge.last_row as u64 + 1) - y - 1,
            );

            // All of it is hidden, or it is not in the part that is drawn now.
            if rect.w <= 0 || rect.h <= 0 || rect.inset(-1).intersect(ui.canvas.clip()).is_empty() {
                continue;
            }

            let (row, column) = (merge.first_row as u64, merge.first_col as usize);
            let cell = self.merged_cell(row, column);
            let fill = cell
                .as_ref()
                .and_then(|c| c.style)
                .and_then(|s| s.fill)
                .map_or(theme.editor, rgb);
            ui.canvas.fill(rect, fill);

            if let Some(cell) = cell {
                let rows = self.shown_before(merge.last_row as u64 + 1) - self.shown_before(row);
                draw_cell(ui, font, rect, &cell, rows as i32);
            }
        }

        // The frame around the selection
        let (sel_bottom, sel_right) = match self.merge_at(self.caret) {
            Some(m) if self.anchor == self.caret => (m.last_row as u64, m.last_col as usize),
            _ => (sel_bottom, sel_right),
        };
        let (x, y) = (x_of(sel_left), y_of(sel_top));
        let bottom = y_of(sel_bottom + 1).min(pane.bottom() + 100);
        let frame = Rect::new(x - 1, y - 1, x_of(sel_right + 1) - x + 1, bottom - y + 1);
        ui.canvas.frame(frame, theme.accent);
        ui.canvas.frame(frame.inset(1), theme.accent);
        ui.canvas.set_clip(old);
        self.edges = edges;
    }

    /// The cells of a row in the given columns, and one to the left whose text may reach into them.
    fn collect(&self, row: u64, first: usize, last: usize, shown: &mut Vec<Shown>) {
        shown.clear();

        match &self.source {
            Source::Rows(rows) => {
                let header = row == 0 && self.frozen().0 == 1;
                rows.for_each_cell(row, |column, text| {
                    if (first..last).contains(&column) {
                        let line = text.lines().next().unwrap_or("");
                        let number = rows.format != Format::Lines && looks_like_number(text);
                        shown.push(Shown {
                            column,
                            text: line
                                [..line.floor_char_boundary(if self.is_lines() { 20_000 } else { 1000 })]
                                .to_owned(),
                            number,
                            right: number,
                            center: false,
                            style: header.then(|| CellStyle {
                                bold: true,
                                ..Default::default()
                            }),
                        });
                    }
                });
            }
            Source::Book(book) => {
                let Some(block) = book.block(row) else {
                    return;
                };

                // Only the nearest text to the left matters, so only that one is written out.
                let mut before = None;
                book.workbook
                    .for_each_cell(block, row as u32, &mut |column, cell| {
                        let column = column as usize;

                        if column >= last {
                            return;
                        }

                        if column >= first {
                            shown.push(book.shown(column, &cell));
                        } else if matches!(cell.value, Value::Text(_)) {
                            before = Some((column, cell));
                        }
                    });

                if let Some((column, cell)) = before {
                    shown.insert(0, book.shown(column, &cell));
                }
            }
        }
    }

    /// The first cell of a merged range.
    fn merged_cell(&self, row: u64, column: usize) -> Option<Shown> {
        let Source::Book(book) = &self.source else {
            return None;
        };

        let cell = book.workbook.cell(book.block(row)?, row as u32, column as u16)?;

        Some(book.shown(column, &cell))
    }

    /// Draws the charts in each pane. Like the cells below it, a chart moves only in the panes that
    /// scroll.
    fn draw_charts(&mut self, ui: &mut Ui, panes: [(Rect, (bool, bool)); 4]) {
        let Source::Book(book) = &mut self.source else {
            return;
        };

        let scale = ui.scale;
        let default_width = self.default_width as f64 * scale as f64;
        let edges = &self.edges;
        let x_of = |col: u16, dx: f32| {
            let known = (col as usize).min(edges.len().saturating_sub(1));
            let beyond = (col as usize - known) as f64 * default_width;

            (edges.get(known).copied().unwrap_or(0.0) + beyond) as i32 + (dx * scale) as i32
        };
        let Book { charts, hidden, .. } = &mut **book;
        let y_of = |row: u32, dy: f32| {
            shown_before(hidden, row.into()) as i32 * self.row_height + (dy * scale) as i32
        };
        let mut room = chart::SHOWN_PIXELS;

        for c in charts {
            let (x, y) = (x_of(c.from.col, c.from.dx), y_of(c.from.row, c.from.dy));
            let (right, bottom) = match c.to {
                ChartEnd::Cell(to) => (x_of(to.col, to.dx), y_of(to.row, to.dy)),
                ChartEnd::Size(w, h) => (x + (w * scale) as i32, y + (h * scale) as i32),
            };
            let places = panes.map(|(pane, scrolls)| {
                let scroll_x = if scrolls.0 { self.scroll.x } else { 0.0 };
                let scroll_y = if scrolls.1 { self.scroll.y } else { 0.0 };
                let rect = Rect::new(
                    self.body.x + (x as f64 - scroll_x) as i32,
                    self.body.y + (y as f64 - scroll_y).round() as i32,
                    right - x,
                    bottom - y,
                );

                (pane, rect)
            });
            let visible = places
                .iter()
                .any(|(pane, rect)| !rect.intersect(*pane).is_empty());
            let drawn = visible && chart::takes_room(&mut room, right - x, bottom - y);

            for (pane, rect) in places {
                if !visible || rect.intersect(pane).is_empty() {
                    continue;
                }

                let old = ui.canvas.push_clip(pane);

                if !rect.intersect(ui.canvas.clip()).is_empty() {
                    if drawn {
                        c.draw(ui, rect);
                    } else {
                        chart::draw_left_out(ui, rect);
                    }
                }

                ui.canvas.set_clip(old);
            }

            if !drawn {
                c.forget_picture();
            }
        }
    }

    fn draw_headers(&mut self, ui: &mut Ui, top: Rect, left: Rect, font: Font) {
        let theme = ui.theme;
        let (sel_top, sel_bottom, sel_left, sel_right) = self.selection();
        let (frozen_rows, frozen_columns) = self.frozen();
        ui.canvas
            .fill(Rect::new(left.x, top.y, top.w, top.h), theme.panel);
        ui.canvas.fill(left, theme.panel);
        let old = ui
            .canvas
            .push_clip(Rect::new(self.body.x, top.y, self.body.w, top.h));
        let frozen_w = self.edge(frozen_columns);
        let from = self
            .edges
            .partition_point(|e| *e <= self.scroll.x + frozen_w)
            .max(1)
            - 1;

        // Only up to the right edge: a CSV row can have millions of columns.
        let to = self
            .edges
            .partition_point(|e| *e < self.scroll.x + self.body.w as f64 + 1.0)
            .min(self.column_count());

        // The moving columns first, so that the frozen ones cover them.
        for column in (from..to).chain(0..frozen_columns) {
            let shift = if column < frozen_columns {
                0.0
            } else {
                self.scroll.x
            };
            let x = self.body.x + (self.edge(column) - shift) as i32;
            let width = (self.edge(column + 1) - self.edge(column)) as i32;

            let rect = Rect::new(x, top.y, width, top.h);
            let selected = (sel_left..=sel_right).contains(&column);
            ui.canvas.fill(rect, theme.panel);

            if selected {
                ui.canvas.fill(rect, theme.active);
            }

            ui.canvas
                .fill(Rect::new(rect.right() - 1, rect.y, 1, rect.h), theme.border);
            let color = if selected { theme.text } else { theme.muted };

            if width > 0 {
                ui.label_centered(font, rect, &column_name(column), color);
            }

            let grip = ui.px(4.0);
            let handle = Rect::new(rect.right() - grip, rect.y, 2 * grip, rect.h);
            ui.hit(handle, Action::ColumnResize(column), Cursor::SizeH);
        }

        ui.canvas.set_clip(old);
        let old = ui.canvas.push_clip(left);
        let height = self.row_height;
        let frozen_places = self.shown_before(frozen_rows);
        let first = (self.scroll.y / height as f64) as u64 + frozen_places;
        let shown = (left.h / height) as u64 + 2;
        let places = self.shown_before(self.row_count());

        for place in (first..(first + shown).min(places)).chain(0..frozen_places) {
            let shift = if place < frozen_places { 0.0 } else { self.scroll.y };
            let y = left.y + (place as f64 * height as f64 - shift).round() as i32;
            let rect = Rect::new(left.x, y, left.w, height);

            if rect.intersect(ui.canvas.clip()).is_empty() {
                continue;
            }

            let row = self.shown_row(place);
            let selected = (sel_top..=sel_bottom).contains(&row);
            ui.canvas.fill(rect, theme.panel);

            if selected {
                ui.canvas.fill(rect, theme.active);
            }

            let number = (row + 1).to_string();
            let width = ui.text.width(font, &number);
            let baseline = ui.text.baseline(font, rect.y, rect.h);
            let edited = matches!(&self.source, Source::Rows(r) if r.is_row_edited(row));
            let color = if edited {
                theme.modified
            } else if selected {
                theme.text
            } else {
                theme.muted
            };
            let x = rect.right() as f32 - width - ui.px(8.0) as f32;
            ui.text.draw(&mut ui.canvas, font, x, baseline, &number, color);
        }

        ui.canvas.set_clip(old);
        ui.canvas.fill(
            Rect::new(left.right() - 1, top.y, 1, left.h + top.h),
            theme.border,
        );
        ui.canvas
            .fill(Rect::new(left.x, top.bottom() - 1, top.w, 1), theme.border);
    }

    fn draw_value_bar(&mut self, ui: &mut Ui, bar: Rect) {
        let theme = ui.theme;
        ui.canvas.fill(bar, theme.panel);
        ui.canvas
            .fill(Rect::new(bar.x, bar.bottom() - 1, bar.w, 1), theme.border);
        let font = ui.font();
        let mut inner = bar;
        inner.cut_left(ui.px(12.0));
        let (row, column) = self.caret;
        let name = format!("{}{}", column_name(column), row + 1);
        let place = inner.cut_left(ui.px(84.0));
        ui.label(font, place, &name, theme.muted);
        ui.canvas.fill(
            Rect::new(inner.x, bar.y + ui.px(7.0), 1, bar.h - ui.px(14.0)),
            theme.border,
        );
        inner.cut_left(ui.px(12.0));
        inner.cut_right(ui.px(12.0));
        // A cell can have 1 MB of text, and this runs with every band.
        let text = self.cell_text(row, column);
        let start = text[..text.floor_char_boundary(2000)].replace(['\r', '\n'], " ");
        ui.label(font, inner, &start, theme.text);
    }

    /// Shows other names of sheets, a part of the bar at a time.
    pub fn scroll_sheets(&mut self, direction: i32) {
        self.sheets_x += direction * self.body.w / 2;
    }

    fn draw_sheets(&mut self, ui: &mut Ui, bar: Rect) {
        let Source::Book(book) = &self.source else {
            return;
        };

        let theme = ui.theme;
        let font = ui.font();
        ui.canvas.fill(bar, theme.panel);
        ui.canvas.fill(Rect::new(bar.x, bar.y, bar.w, 1), theme.border);
        let old = ui.canvas.push_clip(bar);
        let sheets = book.workbook.sheets();
        let widths: Vec<i32> = sheets
            .iter()
            .map(|s| ui.text.width(font, &s.name).ceil() as i32 + ui.px(28.0))
            .collect();
        let shown = |i: &usize| !sheets[*i].hidden;
        let total: i32 = (0..sheets.len()).filter(shown).map(|i| widths[i]).sum();
        let mut names = bar;
        let most = total + ui.px(16.0) - bar.w;

        if most > 0 {
            // Not all names fit, so there are buttons to scroll them.
            let size = ui.px(26.0);

            for (icon, delta) in [('\u{E76C}', 1), ('\u{E76B}', -1)] {
                let button = names.cut_right(size);

                if ui.hit(button, Action::ScrollSheets(delta), Cursor::Arrow) {
                    ui.canvas.fill(button, theme.hover);
                }

                ui.icon(button, icon, 10.0, theme.muted);
            }
        }

        let most = (total + ui.px(16.0) - names.w).max(0);

        if std::mem::take(&mut self.reveal_sheet) {
            let start: i32 = (0..book.sheet).filter(shown).map(|i| widths[i]).sum();
            let end = start + widths[book.sheet] + ui.px(16.0);
            self.sheets_x = self.sheets_x.clamp(end - names.w, start.max(end - names.w));
        }

        self.sheets_x = self.sheets_x.clamp(0, most);
        ui.canvas.push_clip(names);
        let mut x = names.x + ui.px(8.0) - self.sheets_x;

        for (i, sheet) in sheets.iter().enumerate().filter(|(_, s)| !s.hidden) {
            let rect = Rect::new(x, bar.y, widths[i], bar.h);
            x += widths[i];
            let active = i == book.sheet;
            let hovered = ui.hit(
                rect.intersect(names),
                if active { Action::Nothing } else { Action::Sheet(i) },
                Cursor::Hand,
            );

            if active {
                ui.canvas.fill(rect, theme.editor);
                ui.canvas.fill(
                    Rect::new(rect.x, rect.bottom() - ui.px(2.0), rect.w, ui.px(2.0)),
                    theme.accent,
                );
            } else if hovered {
                ui.canvas.fill(rect, theme.hover);
            }

            ui.label_centered(
                font,
                rect,
                &sheet.name,
                if active { theme.text } else { theme.muted },
            );
        }

        ui.canvas.set_clip(old);
    }

    fn draw_edit(&mut self, ui: &mut Ui, focused: bool) {
        let Some(Edit { cell, input, .. }) = &self.edit else {
            return;
        };

        let (row, column) = *cell;
        let (frozen_rows, frozen_columns) = self.frozen();
        let shift_x = if column < frozen_columns {
            0.0
        } else {
            self.scroll.x
        };
        let shift_y = if row < frozen_rows { 0.0 } else { self.scroll.y };
        let x = self.body.x + (self.edge(column) - shift_x) as i32;
        let y = self.body.y + (row as f64 * self.row_height as f64 - shift_y).round() as i32;
        let width = ((self.edge(column + 1) - self.edge(column)) as i32).max(ui.px(160.0));
        let rect = Rect::new(x - 1, y - 1, width + 1, self.row_height + 1);
        let old = ui.canvas.push_clip(self.body);
        ui.canvas.fill(rect, ui.theme.input);
        ui.canvas.frame(rect, ui.theme.accent);
        let pad = ui.px(6.0);
        input.draw(
            ui,
            Rect::new(rect.x + pad, rect.y, rect.w - 2 * pad, rect.h),
            "",
            focused,
        );
        ui.canvas.set_clip(old);
    }
}

impl Book {
    /// A cell as it is drawn.
    fn shown(&self, column: usize, cell: &Cell) -> Shown {
        let style = *self.workbook.style(cell.style);
        let (right, center) = match style.align {
            HAlign::Left => (false, false),
            HAlign::Right => (true, false),
            HAlign::Center => (false, true),
            HAlign::General => match cell.value {
                Value::Number(_) => (true, false),
                Value::Bool(_) | Value::Error(_) => (false, true),
                _ => (false, false),
            },
        };

        let mut text = self.workbook.format(cell);

        // Thousands of cells can share one long text, and a row keeps those of all its cells, also
        // of the hidden ones.
        if text.len() > MAX_SHOWN_BYTES {
            text = text[..text.floor_char_boundary(MAX_SHOWN_BYTES)].to_owned();
        }

        Shown {
            column,
            text,
            number: matches!(cell.value, Value::Number(_)),
            right,
            center,
            style: Some(style),
        }
    }

    /// The part of the sheet that has this row. The parts are in order.
    fn block(&self, row: u64) -> Option<&RowBlock> {
        let at = self.blocks.partition_point(|b| (b.rows().1 as u64) < row);

        self.blocks
            .get(at)
            .filter(|b| b.rows().0 as u64 <= row)
            .map(Arc::as_ref)
    }
}

fn draw_cell(ui: &mut Ui, font: Font, rect: Rect, cell: &Shown, rows: i32) {
    let theme = ui.theme;
    let style = cell.style.unwrap_or_default();

    if style.borders != [false; 4] {
        let color = mix(theme.editor, theme.text, 130);
        let sides = [
            Rect::new(rect.x - 1, rect.y, 1, rect.h),
            Rect::new(rect.x - 1, rect.y - 1, rect.w + 1, 1),
            Rect::new(rect.right() - 1, rect.y, 1, rect.h),
            Rect::new(rect.x - 1, rect.bottom() - 1, rect.w + 1, 1),
        ];

        for (side, _) in sides.into_iter().zip(style.borders).filter(|(_, on)| *on) {
            ui.canvas.fill(side, color);
        }
    }

    if cell.text.is_empty() {
        return;
    }

    let font = if style.bold || style.italic {
        ui.text
            .font(Family::Ui, 12.5 * ui.scale, style.bold, style.italic)
    } else {
        font
    };
    let color = match (style.color, style.fill) {
        // Black on a dark theme would be invisible without its own background.
        (Some(color), None) if theme.dark && brightness(color) < 110 => theme.text,
        (Some(color), None) if !theme.dark && brightness(color) > 230 => theme.text,
        (Some(color), _) => rgb(color),
        (None, Some(fill)) => rgb(if brightness(fill) > 130 {
            0x1E222A
        } else {
            0xF2F4F8
        }),
        (None, None) => theme.text,
    };
    let pad = ui.px(6.0);
    let mut inner = Rect::new(rect.x + pad, rect.y, rect.w - 2 * pad, rect.h);
    let old = ui.canvas.push_clip(rect);

    if rows > 1 && style.wrap && !cell.number {
        let height = (ui.text.height(font) * 1.1) as i32;
        let lines = wrap(ui, font, &cell.text, inner.w as f32);
        inner.cut_top(((inner.h - height * lines.len() as i32) / 2).max(0));

        for line in lines {
            let row = inner.cut_top(height);
            align(ui, font, row, &line, cell, color);
        }
    } else {
        let line = cell.text.lines().next().unwrap_or("");
        let width = ui.text.width(font, line);

        // A number that does not fit gets less room at the sides, so that it keeps its last digits.
        if cell.number && width > inner.w as f32 {
            inner = Rect::new(rect.x + 1, rect.y, rect.w - 2, rect.h);
        }

        if cell.number && width > inner.w as f32 {
            let count = (inner.w as f32 / ui.text.width(font, "#")) as usize;
            ui.label(font, inner, &"#".repeat(count), color);
        } else {
            let from = align(ui, font, inner, line, cell, color);
            let baseline = ui.text.baseline(font, inner.y, inner.h);

            if style.underline {
                ui.canvas.fill(
                    Rect::new(from as i32, baseline + ui.px(2.0), width as i32, 1),
                    color,
                );
            }

            if style.strike {
                ui.canvas.fill(
                    Rect::new(from as i32, baseline - ui.px(4.0), width as i32, 1),
                    color,
                );
            }
        }
    }

    ui.canvas.set_clip(old);
}

fn align(ui: &mut Ui, font: Font, rect: Rect, text: &str, cell: &Shown, color: u32) -> f32 {
    let free = rect.w as f32 - ui.text.width(font, text);
    let shift = if cell.right {
        // Text that does not fit shows its start.
        free.max(0.0)
    } else if cell.center {
        (free / 2.0).max(0.0)
    } else {
        0.0
    };
    let x = rect.x as f32 + shift;
    let baseline = ui.text.baseline(font, rect.y, rect.h);
    ui.text.draw(&mut ui.canvas, font, x, baseline, text, color);

    x
}

pub fn brightness(color: u32) -> u32 {
    ((color >> 16 & 255) * 30 + (color >> 8 & 255) * 59 + (color & 255) * 11) / 100
}

fn find_in_blocks(
    workbook: &Workbook,
    blocks: &[Arc<RowBlock>],
    is_hidden: &dyn Fn(u32, usize) -> bool,
    pattern: &Regex,
    from: CellPos,
    forward: bool,
    cancel: &AtomicBool,
) -> Option<CellPos> {
    // The first and last match on each side of the caret are enough for both directions.
    let start = (from.row, from.column);
    let mut before: Option<CellPos> = None;
    let mut after: Option<CellPos> = None;
    // The cell where the search starts is the last one to be found.
    let mut here = None;

    for block in blocks {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }

        let (first, last) = block.rows();

        for row in first..=last {
            workbook.for_each_cell(block, row, &mut |column, cell| {
                let at = (row as u64, column as usize);

                if is_hidden(row, at.1) {
                    return;
                }

                let side = match at.cmp(&start) {
                    std::cmp::Ordering::Less => &mut before,
                    std::cmp::Ordering::Equal => &mut here,
                    std::cmp::Ordering::Greater => &mut after,
                };

                // Forward wants the first match of a side, backward the last one.
                if (forward && side.is_some()) || !pattern.is_match(&workbook.format(&cell)) {
                    return;
                }

                *side = Some(CellPos {
                    row: at.0,
                    column: at.1,
                });
            });

            if forward && after.is_some() {
                return after;
            }
        }
    }

    if forward {
        after.or(before).or(here)
    } else {
        before.or(after).or(here)
    }
}

/// How many rows above `row` are not among the hidden ones.
fn shown_before(hidden: &[u32], row: u64) -> u64 {
    row - hidden.partition_point(|h| u64::from(*h) < row) as u64
}

/// The row that is not hidden and has `place` such rows above it.
fn shown_row(hidden: &[u32], place: u64) -> u64 {
    let (mut low, mut high) = (0, hidden.len());

    // Each hidden row up to there moves it one further down.
    while low < high {
        let middle = (low + high) / 2;

        if u64::from(hidden[middle]) <= place + middle as u64 {
            low = middle + 1;
        } else {
            high = middle;
        }
    }

    place + low as u64
}

/// 1234567 becomes "1,234,567".
pub fn group(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::new();

    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push(',');
        }

        text.push(c);
    }

    text
}

fn trim_number(number: f64) -> String {
    let text = format!("{number:.4}");

    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn loading(progress: f32) -> String {
    if progress >= 1.0 {
        String::new()
    } else {
        format!("Loading {}%", (progress * 100.0) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::super::doc::tests::{fixture, ui};
    use super::*;
    use kilat_core::office::sheet::{Anchor, Chart, ChartKind, ColumnWidth, Grouping, Plot, Series};

    const AREA: Rect = Rect::new(0, 0, 1000, 700);

    fn grid() -> Grid {
        let workbook = Arc::new(Workbook::open(&fixture("view.xlsx")).unwrap());
        let mut grid = Grid::workbook(workbook.clone());
        grid.start_sheet(0);
        workbook
            .load_sheet(0, &mut |event| {
                grid.add(event);
                true
            })
            .unwrap();
        // The frame of the selection would be in the way.
        grid.caret = (20, 0);
        grid.anchor = grid.caret;

        grid
    }

    fn cell(grid: &Grid, row: i32, column: usize) -> Rect {
        let (left, right) = (grid.edge(column) as i32, grid.edge(column + 1) as i32);

        Rect::new(
            grid.body.x + left,
            grid.body.y + row * grid.row_height,
            right - left - 1,
            grid.row_height - 1,
        )
    }

    fn pixels(ui: &Ui, rect: Rect) -> Vec<u32> {
        let mut pixels = Vec::new();

        for y in rect.y..rect.bottom() {
            let start = (y * AREA.w + rect.x) as usize;
            pixels.extend(&ui.canvas.pixels()[start..start + rect.w as usize]);
        }

        pixels
    }

    fn column_chart(from: Anchor, to: ChartEnd) -> Chart {
        Chart {
            from,
            to,
            title: String::new(),
            x_title: String::new(),
            y_title: String::new(),
            legend: None,
            value_format: "General".into(),
            second_format: "General".into(),
            date1904: false,
            unsupported: None,
            plots: vec![Plot {
                kind: ChartKind::Column,
                grouping: Grouping::Clustered,
                secondary_axis: false,
                series: vec![Series {
                    values: vec![Some(1.0); 4],
                    ..Series::default()
                }],
            }],
        }
    }

    #[test]
    fn a_merged_cell_does_not_show_its_neighbour() {
        let (mut ui, mut grid) = (ui(AREA.w, AREA.h), grid());
        grid.draw(&mut ui, AREA, false);
        let first = pixels(&ui, cell(&grid, 0, 0));
        assert!(first.contains(&rgb(0xFFFF00)));
        let merged = pixels(&ui, cell(&grid, 0, 1));
        assert!(merged.iter().all(|p| *p == ui.theme.editor));
    }

    #[test]
    fn a_hidden_column_shows_nothing() {
        let (mut ui, mut grid) = (ui(AREA.w, AREA.h), grid());
        grid.draw(&mut ui, AREA, false);
        assert_eq!(grid.edge(4), grid.edge(5));
        let after = pixels(&ui, cell(&grid, 1, 5));
        assert!(after.iter().all(|p| *p == ui.theme.editor));
        // Hiding H and everything after it changes no other width.
        assert_eq!(grid.edge(7) - grid.edge(6), 64.0);
        assert_eq!(grid.edge(8), grid.edge(7));
    }

    #[test]
    fn a_number_without_room_does_not_look_like_another_one() {
        let (mut ui, mut grid) = (ui(AREA.w, AREA.h), grid());
        grid.draw(&mut ui, AREA, false);
        let (one, other) = (pixels(&ui, cell(&grid, 2, 3)), pixels(&ui, cell(&grid, 3, 3)));
        assert!(one == other, "without room, every number looks the same");
        assert!(one.iter().any(|p| *p != ui.theme.editor));
    }

    #[test]
    fn a_search_passes_over_hidden_rows() {
        let mut grid = grid();
        let find = |grid: &Grid| {
            let any = Regex::new(".").unwrap();
            grid.finder(any, true)(&AtomicBool::new(false)).unwrap().unwrap()
        };
        let first = find(&grid);
        grid.add(SheetEvent::HiddenRows(vec![first.row as u32]));
        assert_ne!(find(&grid).row, first.row);
    }

    #[test]
    fn hidden_rows_take_no_room() {
        let (mut ui, mut grid) = (ui(AREA.w, AREA.h), grid());
        grid.draw(&mut ui, AREA, false);
        let third = pixels(&ui, cell(&grid, 2, 3));
        grid.add(SheetEvent::HiddenRows(vec![1]));
        grid.draw(&mut ui, AREA, false);
        assert!(pixels(&ui, cell(&grid, 1, 3)) == third);
        let in_second_place = grid.body.y + grid.row_height + 2;
        assert_eq!(grid.cell_at(grid.body.x + 5, in_second_place).0, 2);
        grid.select(0, 0);
        grid.step(GridMove::Down, false);
        assert_eq!(grid.caret, (2, 0));
        grid.step(GridMove::Up, false);
        assert_eq!(grid.caret, (0, 0));
    }

    #[test]
    fn keys_pass_over_hidden_columns() {
        let (mut ui, mut grid) = (ui(AREA.w, AREA.h), grid());
        grid.draw(&mut ui, AREA, false);
        // E is hidden, and all columns from H on.
        grid.select(1, 3);
        grid.step(GridMove::Right, false);
        assert_eq!(grid.caret, (1, 5));
        grid.step(GridMove::Left, false);
        assert_eq!(grid.caret, (1, 3));
        grid.step(GridMove::RowEnd, false);
        assert_eq!(grid.caret, (1, 6));
        grid.step(GridMove::Right, false);
        assert_eq!(grid.caret, (1, 6));

        let mut layout = Layout {
            default_width: 64.0,
            default_height: 20.0,
            ..Layout::default()
        };
        layout.columns.push(ColumnWidth {
            first: 0,
            last: 0,
            width: 0.0,
        });
        grid.select(0, 0);
        grid.add(SheetEvent::Layout(layout));
        assert_eq!(grid.caret, (0, 1));
    }

    #[test]
    fn a_number_is_never_cut() {
        let mut ui = ui(AREA.w, AREA.h);
        let number = |text: &str| Shown {
            column: 0,
            text: text.to_owned(),
            number: true,
            right: true,
            center: false,
            style: None,
        };
        let draw = |ui: &mut Ui, text: &str, width: i32| {
            let font = ui.font();
            ui.canvas.fill(AREA, ui.theme.editor);
            let rect = Rect::new(10, 10, width, 40);
            draw_cell(ui, font, rect, &number(text), 1);

            pixels(ui, Rect::new(0, 10, 400, 40))
        };
        let inked = |ui: &Ui, pixels: &[u32]| {
            let columns: Vec<usize> = (0..400)
                .filter(|x| pixels.iter().skip(*x).step_by(400).any(|p| *p != ui.theme.editor))
                .collect();

            columns.last().map_or(0, |last| last - columns[0] + 1)
        };

        for scale in [1.0, 1.25, 1.5, 2.0] {
            ui.scale = scale;
            let drawn = draw(&mut ui, "12345678", 300);
            let whole = inked(&ui, &drawn);

            for width in 30..200 {
                let drawn = draw(&mut ui, "12345678", width);
                // Without room, every number of this length looks the same.
                let hashes = drawn == draw(&mut ui, "87654321", width);
                assert!(
                    hashes || inked(&ui, &drawn) + 1 >= whole,
                    "scale {scale}, width {width}"
                );
            }
        }
    }

    #[test]
    fn charts_on_one_spot_do_not_all_keep_a_picture() {
        let (mut ui, mut grid) = (ui(AREA.w, AREA.h), grid());
        let at = Anchor::default();
        let charts = vec![column_chart(at, ChartEnd::Size(900.0, 600.0)); 100];
        grid.add(SheetEvent::Charts(charts));
        grid.draw(&mut ui, AREA, false);
        let Source::Book(book) = &grid.source else {
            unreachable!()
        };
        let pictures = book.charts.iter().filter(|c| c.has_picture()).count();
        assert!(
            pictures > 30 && pictures as i64 <= chart::SHOWN_PIXELS / (890 * 590),
            "{pictures}"
        );
    }

    #[test]
    fn only_the_start_of_a_very_long_text_is_kept_for_drawing() {
        let grid = grid();
        let Source::Book(book) = &grid.source else {
            unreachable!()
        };
        let long = "é".repeat(100_000);
        let cell = Cell {
            value: Value::Text(&long),
            style: 0,
        };
        assert_eq!(book.shown(0, &cell).text.len(), 4096);
    }

    #[test]
    fn the_sum_follows_the_edits() {
        let path = std::env::temp_dir().join(format!("kilat-grid-sum-{}.csv", std::process::id()));
        std::fs::write(&path, "1,2\n3,4\n").unwrap();
        let rows = Arc::new(RowFile::open(&path, None).unwrap());
        rows.scan(|| ());
        // The number of columns is known once a row was read.
        rows.cell(0, 0);
        let mut grid = Grid::rows(rows);
        grid.select_all();
        let sum = |grid: &Grid| grid.status().pop().unwrap();
        assert_eq!(sum(&grid), "Sum 10   Count 4");
        grid.paste("5");
        grid.select_all();
        assert_eq!(sum(&grid), "Sum 14   Count 4");
        grid.undo();
        grid.select_all();
        assert_eq!(sum(&grid), "Sum 10   Count 4");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_large_frozen_part_leaves_room_to_scroll() {
        let (mut ui, mut grid) = (ui(AREA.w, AREA.h), grid());
        let frozen = Layout {
            default_width: 64.0,
            default_height: 20.0,
            frozen_rows: 1_000_000,
            frozen_cols: 16_000,
            ..Layout::default()
        };
        grid.add(SheetEvent::Layout(frozen));
        grid.draw(&mut ui, AREA, false);
        let (rows, columns) = grid.frozen();
        let height = rows as i32 * grid.row_height;
        assert!(rows > 5 && height <= grid.body.h * 2 / 3);
        assert!(columns > 2 && grid.edge(columns) <= (grid.body.w * 2 / 3) as f64);
        // The first row that scrolls comes right after the last one that does not.
        let below = grid.cell_at(grid.body.x + 5, grid.body.y + height + 2);
        assert_eq!(below.0, rows);
    }

    #[test]
    fn a_chart_moves_with_the_cells_below_it() {
        let (mut ui, mut grid) = (ui(AREA.w, AREA.h), grid());
        let layout = Layout {
            default_width: 64.0,
            default_height: 20.0,
            frozen_rows: 10,
            ..Layout::default()
        };
        grid.add(SheetEvent::Layout(layout));
        let at = |row, col| Anchor {
            row,
            col,
            ..Anchor::default()
        };
        let charts = vec![
            column_chart(at(1, 1), ChartEnd::Cell(at(8, 5))),
            column_chart(at(100, 1), ChartEnd::Size(200.0, 100.0)),
        ];
        grid.add(SheetEvent::Charts(charts));
        grid.draw(&mut ui, AREA, false);
        let place = Rect::new(
            grid.body.x + 70,
            grid.body.y + grid.row_height + 5,
            100,
            6 * grid.row_height,
        );
        let before = pixels(&ui, place);
        assert!(before.contains(&ui.theme.popup));
        grid.scroll.jump_to(0.0, 400.0);
        grid.draw(&mut ui, AREA, false);
        assert!(
            pixels(&ui, place) == before,
            "the frozen rows stay, and so does the chart on them"
        );

        let Source::Book(book) = &grid.source else {
            unreachable!()
        };
        let pictures: Vec<bool> = book.charts.iter().map(|c| c.has_picture()).collect();
        assert_eq!(pictures, [true, false], "only a visible chart keeps its picture");
    }
}
