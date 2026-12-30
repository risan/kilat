//! One model for .xlsx, .xlsm and .xls, filled by streaming readers.

use super::file::SharedFile;
use super::numfmt::{NumberFormat, clamp_code};
use super::{xls, xlsx};
use anyhow::{Context, Result, bail};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::Ordering;

pub(super) const MAX_ROWS: u32 = 1_048_576;
pub(super) const MAX_COLS: u32 = 16_384;
/// Excel allows 32,767 characters in a cell.
pub(super) const MAX_CELL_TEXT: usize = 4 * 32_767;

pub struct Workbook {
    pub(super) sheets: Vec<SheetInfo>,
    pub(super) styles: Styles,
    pub(super) strings: Strings,
    pub(super) date1904: bool,
    pub(super) source: Source,
}

pub(super) enum Source {
    Xlsx(xlsx::Book),
    Xls(xls::Book),
}

pub(super) struct Styles {
    pub cells: Vec<CellStyle>,
    /// For each style the index of its number format.
    pub format_of: Vec<u16>,
    pub formats: Vec<NumberFormat>,
}

impl Styles {
    pub fn new() -> Styles {
        Styles {
            cells: Vec::new(),
            format_of: Vec::new(),
            formats: vec![NumberFormat::parse("General")],
        }
    }

    pub fn format(&self, style: u16) -> &NumberFormat {
        let index = self.format_of.get(usize::from(style)).copied().unwrap_or(0);
        &self.formats[usize::from(index)]
    }
}

/// Many strings in one buffer.
#[derive(Default)]
pub(super) struct Strings {
    text: String,
    ends: Vec<u32>,
}

impl Strings {
    pub fn push(&mut self, text: &str) -> Result<()> {
        self.text.push_str(clamp_text(text));
        self.ends
            .push(u32::try_from(self.text.len()).context("the workbook has more than 4 GB of text")?);

        Ok(())
    }

    fn get(&self, index: usize) -> &str {
        let Some(end) = self.ends.get(index) else {
            return "";
        };

        let start = if index == 0 { 0 } else { self.ends[index - 1] };
        &self.text[start as usize..*end as usize]
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn shrink(&mut self) {
        self.text.shrink_to_fit();
        self.ends.shrink_to_fit();
    }
}

fn clamp_text(text: &str) -> &str {
    &text[..text.floor_char_boundary(MAX_CELL_TEXT)]
}

#[derive(Clone, Debug)]
pub struct SheetInfo {
    pub name: String,
    pub hidden: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HAlign {
    /// Numbers right, text left, booleans and errors centred.
    #[default]
    General,
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct CellStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// 0xRRGGBB. None means the default text or no fill.
    pub color: Option<u32>,
    pub fill: Option<u32>,
    pub align: HAlign,
    pub wrap: bool,
    /// Has a visible border on: left, top, right, bottom.
    pub borders: [bool; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value<'a> {
    Empty,
    Number(f64),
    Text(&'a str),
    Bool(bool),
    Error(&'static str),
}

#[derive(Clone, Copy, Debug)]
pub struct Cell<'a> {
    pub value: Value<'a>,
    /// Pass it to `Workbook::style` and `Workbook::format`.
    pub style: u16,
}

/// Some consecutive rows of a sheet. Rows without cells are not stored.
pub struct RowBlock {
    rows: Vec<u32>,
    /// Where the cells of each row start, and the end of the last row.
    starts: Vec<u32>,
    cols: Vec<u16>,
    styles: Vec<u16>,
    values: Vec<PackedValue>,
    /// Text that is not in the shared strings.
    text: Strings,
}

/// A number, or anything else hidden in the bits of a NaN: a kind and 48 bits of data.
#[derive(Clone, Copy)]
pub(super) struct PackedValue(u64);

const DATA: u64 = 0xFFFF_FFFF_FFFF;
const KIND_EMPTY: u64 = 0xFFF9;
const KIND_SHARED: u64 = 0xFFFA;
const KIND_LOCAL: u64 = 0xFFFB;
const KIND_BOOL: u64 = 0xFFFC;
const KIND_ERROR: u64 = 0xFFFD;

const ERRORS: [&str; 15] = [
    "#NULL!",
    "#DIV/0!",
    "#VALUE!",
    "#REF!",
    "#NAME?",
    "#NUM!",
    "#N/A",
    "#GETTING_DATA",
    "#SPILL!",
    "#CALC!",
    "#FIELD!",
    "#BLOCKED!",
    "#CONNECT!",
    "#BUSY!",
    "#UNKNOWN!",
];

impl PackedValue {
    pub const EMPTY: PackedValue = PackedValue(KIND_EMPTY << 48);

    pub fn number(value: f64) -> PackedValue {
        if value.is_finite() {
            PackedValue(value.to_bits())
        } else {
            PackedValue::error("#NUM!")
        }
    }

    pub fn shared(index: u32) -> PackedValue {
        PackedValue(KIND_SHARED << 48 | u64::from(index))
    }

    pub fn bool(value: bool) -> PackedValue {
        PackedValue(KIND_BOOL << 48 | u64::from(value))
    }

    pub fn error(text: &str) -> PackedValue {
        let index = ERRORS
            .iter()
            .position(|known| *known == text)
            .unwrap_or(ERRORS.len() - 1);
        PackedValue(KIND_ERROR << 48 | index as u64)
    }
}

impl RowBlock {
    /// First and last row (zero-based) that this block holds.
    pub fn rows(&self) -> (u32, u32) {
        (
            self.rows.first().copied().unwrap_or(0),
            self.rows.last().copied().unwrap_or(0),
        )
    }

    /// One more than the last column with a cell.
    pub fn columns(&self) -> usize {
        self.cols.iter().max().map_or(0, |col| usize::from(*col) + 1)
    }

    fn new() -> RowBlock {
        RowBlock {
            rows: Vec::new(),
            starts: vec![0],
            cols: Vec::new(),
            styles: Vec::new(),
            values: Vec::new(),
            text: Strings::default(),
        }
    }

    fn cells_of(&self, row: u32) -> std::ops::Range<usize> {
        let first = self.rows().0;
        // Most sheets have no gaps, then the row is where one expects it.
        let expected = row.wrapping_sub(first) as usize;
        let index = if self.rows.get(expected) == Some(&row) {
            expected
        } else {
            match self.rows.binary_search(&row) {
                Ok(index) => index,
                Err(_) => return 0..0,
            }
        };

        self.starts[index] as usize..self.starts[index + 1] as usize
    }
}

enum Room {
    Ready,
    /// The position does not exist, or a cell at or after it came before.
    Taken,
    /// The receiver wants no more.
    Stopped,
}

/// Collects cells, which must come in order, and sends them on in blocks.
pub(super) struct BlockWriter<'a> {
    sink: &'a mut dyn FnMut(SheetEvent) -> bool,
    block: RowBlock,
    block_rows: usize,
    /// The first position that is still free, as row and column.
    next: (u32, u32),
    /// All cells of a sheet that are not in order, until the end.
    disorder: Option<Vec<LooseCell>>,
    /// Hidden rows that were not sent yet.
    hidden: Vec<u32>,
    /// Some cells or merged ranges contradict others, and are left out.
    pub dropped: bool,
}

struct LooseCell {
    position: (u32, u32),
    style: u16,
    value: PackedValue,
}

impl<'a> BlockWriter<'a> {
    /// The first block is small, so that the screen fills at once.
    const FIRST_ROWS: usize = 200;
    const ROWS: usize = 4096;
    const CELLS: usize = 1 << 18;
    const TEXT: usize = 16 << 20;

    pub fn new(sink: &'a mut dyn FnMut(SheetEvent) -> bool) -> BlockWriter<'a> {
        BlockWriter {
            sink,
            block: RowBlock::new(),
            block_rows: Self::FIRST_ROWS,
            next: (0, 0),
            disorder: None,
            hidden: Vec::new(),
            dropped: false,
        }
    }

    /// From now on cells may come in any order. It takes more memory, and nothing is sent until
    /// the end.
    pub fn allow_disorder(&mut self) {
        self.disorder = Some(Vec::new());
    }

    pub fn hide_row(&mut self, row: u32) {
        if row < MAX_ROWS {
            self.hidden.push(row);
        }
    }

    /// Sends the merged ranges. Excel does not allow them to overlap, and with that no screen has
    /// more of them than it has cells. Returns false when the receiver wants no more.
    pub fn send_merges(&mut self, merges: Vec<CellRange>) -> bool {
        let count = merges.len();
        let merges = disjoint(merges);
        self.dropped |= merges.len() < count;

        self.send(SheetEvent::Merges(merges))
    }

    /// Adds a cell. Returns false when the receiver wants no more.
    pub fn push(&mut self, row: u32, col: u32, style: u16, value: PackedValue) -> bool {
        match self.make_room(row, col) {
            Room::Ready => self.add(row, col, style, value),
            Room::Taken => {}
            Room::Stopped => return false,
        }

        true
    }

    /// Adds a cell with text that is not in the shared strings.
    pub fn push_text(&mut self, row: u32, col: u32, style: u16, text: &str) -> Result<bool> {
        match self.make_room(row, col) {
            Room::Ready => {
                let index = self.block.text.ends.len() as u64;
                self.block.text.push(text)?;
                self.add(row, col, style, PackedValue(KIND_LOCAL << 48 | index));
            }
            Room::Taken => {}
            Room::Stopped => return Ok(false),
        }

        Ok(true)
    }

    fn make_room(&mut self, row: u32, col: u32) -> Room {
        if row >= MAX_ROWS || col >= MAX_COLS {
            self.dropped = true;
            return Room::Taken;
        }

        if self.disorder.is_some() {
            return Room::Ready;
        }

        if (row, col) < self.next {
            self.dropped = true;
            return Room::Taken;
        }

        if self.block.rows.last() != Some(&row) {
            let full = self.block.rows.len() >= self.block_rows
                || self.block.values.len() >= Self::CELLS
                || self.block.text.text.len() >= Self::TEXT;
            if full && !self.flush() {
                return Room::Stopped;
            }

            self.block.rows.push(row);
            self.block.starts.push(self.block.values.len() as u32);
        }

        Room::Ready
    }

    fn add(&mut self, row: u32, col: u32, style: u16, value: PackedValue) {
        if let Some(cells) = &mut self.disorder {
            cells.push(LooseCell {
                position: (row, col),
                style,
                value,
            });
            return;
        }

        self.block.cols.push(col as u16);
        self.block.styles.push(style);
        self.block.values.push(value);
        *self.block.starts.last_mut().expect("never empty") += 1;
        self.next = (row, col + 1);
    }

    pub fn send(&mut self, event: SheetEvent) -> bool {
        (self.sink)(event)
    }

    /// Sends what is left. Returns false when the receiver wants no more.
    pub fn finish(&mut self) -> bool {
        let Some(mut cells) = self.disorder.take() else {
            return self.flush();
        };

        // Of cells in the same place the last one counts, but an empty one never hides another.
        cells.sort_by_key(|cell| (cell.position, cell.value.0 != PackedValue::EMPTY.0));
        let text = std::mem::take(&mut self.block.text);
        let mut cells = cells.into_iter().peekable();
        while let Some(cell) = cells.next() {
            if cells.peek().is_some_and(|next| next.position == cell.position) {
                continue;
            }

            let (row, col) = cell.position;
            let go_on = if cell.value.0 >> 48 == KIND_LOCAL {
                let text = text.get((cell.value.0 & DATA) as usize);
                self.push_text(row, col, cell.style, text).unwrap_or(false)
            } else {
                self.push(row, col, cell.style, cell.value)
            };
            if !go_on {
                return false;
            }
        }

        self.flush()
    }

    fn flush(&mut self) -> bool {
        // Before the rows, so that no hidden one is on the screen for a moment.
        if !self.hidden.is_empty() && !(self.sink)(SheetEvent::HiddenRows(std::mem::take(&mut self.hidden))) {
            return false;
        }

        if self.block.rows.is_empty() {
            return true;
        }

        let mut block = std::mem::replace(&mut self.block, RowBlock::new());
        self.block_rows = Self::ROWS;
        block.rows.shrink_to_fit();
        block.starts.shrink_to_fit();
        block.cols.shrink_to_fit();
        block.styles.shrink_to_fit();
        block.values.shrink_to_fit();
        block.text.shrink();

        (self.sink)(SheetEvent::Rows(block))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnWidth {
    pub first: u16,
    pub last: u16,
    /// Pixels at 96 dpi. 0 for a hidden column.
    pub width: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellRange {
    pub first_row: u32,
    pub first_col: u16,
    pub last_row: u32,
    pub last_col: u16,
}

/// The ranges that share no cell with one before them, in the order of their first rows.
fn disjoint(mut merges: Vec<CellRange>) -> Vec<CellRange> {
    merges.sort_by_key(|merge| (merge.first_row, merge.first_col));
    // The ranges that can still meet a later one, by their first column. They share no column.
    let mut open: BTreeMap<u16, (u16, u32)> = BTreeMap::new();
    merges.retain(|merge| {
        while let Some((&first_col, &(last_col, last_row))) = open.range(..=merge.last_col).next_back() {
            if last_row < merge.first_row {
                open.remove(&first_col);
                continue;
            }

            if last_col >= merge.first_col {
                return false;
            }

            break;
        }

        open.insert(merge.first_col, (merge.last_col, merge.last_row));
        true
    });

    merges
}

#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub columns: Vec<ColumnWidth>,
    pub default_width: f32,
    /// Pixels at 96 dpi.
    pub default_height: f32,
    pub frozen_rows: u32,
    pub frozen_cols: u16,
    pub hide_gridlines: bool,
}

impl Layout {
    /// The width of each column up to the last one with its own width.
    pub fn widths(&self) -> Vec<f32> {
        let mut widths = Vec::new();
        for column in &self.columns {
            let last = usize::from(column.last).min(MAX_COLS as usize - 1);
            if widths.len() <= last {
                widths.resize(last + 1, self.default_width);
            }

            if let Some(range) = widths.get_mut(usize::from(column.first)..=last) {
                range.fill(column.width);
            }
        }

        widths
    }
}

/// What a sheet sends while it loads, in file order.
pub enum SheetEvent {
    Layout(Layout),
    Rows(RowBlock),
    Merges(Vec<CellRange>),
    /// Rows that the sheet does not show. They come before the rows with their cells.
    HiddenRows(Vec<u32>),
    Charts(Vec<Chart>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartKind {
    /// Vertical bars.
    Column,
    /// Horizontal bars.
    Bar,
    Line,
    Area,
    Pie,
    Doughnut,
    Scatter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Grouping {
    #[default]
    Clustered,
    Stacked,
    PercentStacked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegendPos {
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Clone, Debug, Default)]
pub struct Series {
    pub name: String,
    pub color: Option<u32>,
    /// Colours of single points (pie slices), as (point index, 0xRRGGBB).
    pub point_colors: Vec<(u32, u32)>,
    pub categories: Vec<String>,
    /// The x values of a scatter chart.
    pub x: Vec<Option<f64>>,
    /// The file gives no x values, or only texts. Then the points of a scatter chart are numbered,
    /// as Excel does it. Otherwise a point without a value in `x` has no place.
    pub numbered: bool,
    pub values: Vec<Option<f64>>,
}

/// A combined chart (columns with a line) has more than one plot.
#[derive(Clone, Debug)]
pub struct Plot {
    pub kind: ChartKind,
    pub grouping: Grouping,
    pub secondary_axis: bool,
    pub series: Vec<Series>,
}

/// A corner: a cell, and the offset inside it in pixels at 96 dpi.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Anchor {
    pub col: u16,
    pub row: u32,
    pub dx: f32,
    pub dy: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ChartEnd {
    Cell(Anchor),
    /// Width and height in pixels at 96 dpi.
    Size(f32, f32),
}

#[derive(Clone, Debug)]
pub struct Chart {
    pub from: Anchor,
    pub to: ChartEnd,
    pub title: String,
    /// Below the chart. For horizontal bars that is the title of the values.
    pub x_title: String,
    /// Left of the chart.
    pub y_title: String,
    pub legend: Option<LegendPos>,
    /// Number format code of the value axis, such as `0%`.
    pub value_format: String,
    /// The same for the second value axis, when there is one.
    pub second_format: String,
    /// The day 0 of the dates in the formats is in 1904.
    pub date1904: bool,
    pub plots: Vec<Plot>,
    /// Says that the chart, or a part of it, is of a kind that is not drawn.
    pub unsupported: Option<&'static str>,
}

impl Workbook {
    /// Reads the sheet list, styles and shared strings. The file type comes from the content.
    pub fn open(path: &Path) -> Result<Workbook> {
        let mut file = SharedFile::open(path)?;
        let mut start = Vec::new();
        file.by_ref().take(8).read_to_end(&mut start)?;
        file.seek(SeekFrom::Start(0))?;

        if start.starts_with(b"PK") {
            return xlsx::open(file);
        }

        if start == super::cfb::SIGNATURE {
            return xls::open(file);
        }

        // Before Excel 97 an .xls file was a bare list of records, which starts with a BOF record.
        if matches!(start[..], [0x09, 0x00 | 0x02 | 0x04 | 0x08, _, 0x00, ..]) {
            bail!(xls::TOO_OLD);
        }

        bail!("This is not an Excel file.");
    }

    pub fn sheets(&self) -> &[SheetInfo] {
        &self.sheets
    }

    /// A sentence for the reader when something is missing. Ask again after a sheet was loaded, since
    /// its charts are only read then.
    pub fn warning(&self) -> Option<&'static str> {
        let missing = match &self.source {
            Source::Xlsx(book) => book.package.is_incomplete(),
            Source::Xls(book) => book.incomplete.load(Ordering::Relaxed),
        };

        missing.then_some("Part of this workbook could not be read.")
    }

    /// Streams one sheet. Return false from `sink` to stop early.
    pub fn load_sheet(&self, index: usize, sink: &mut dyn FnMut(SheetEvent) -> bool) -> Result<()> {
        match &self.source {
            Source::Xlsx(book) => book.load_sheet(self, index, sink),
            Source::Xls(book) => book.load_sheet(self, index, sink),
        }
    }

    pub fn style(&self, style: u16) -> &CellStyle {
        static DEFAULT: CellStyle = CellStyle {
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            color: None,
            fill: None,
            align: HAlign::General,
            wrap: false,
            borders: [false; 4],
        };

        self.styles.cells.get(usize::from(style)).unwrap_or(&DEFAULT)
    }

    /// Whether an empty cell with this style has something to draw.
    pub(super) fn shows_empty(&self, style: u16) -> bool {
        let style = self.style(style);
        style.fill.is_some() || style.borders != [false; 4]
    }

    pub fn cell<'a>(&'a self, block: &'a RowBlock, row: u32, col: u16) -> Option<Cell<'a>> {
        let cells = block.cells_of(row);
        let cols = &block.cols[cells.clone()];
        let index = if cols.get(usize::from(col)) == Some(&col) {
            usize::from(col)
        } else {
            cols.binary_search(&col).ok()?
        };

        Some(self.unpack(block, cells.start + index))
    }

    /// Calls `f` for each stored cell of `row`, left to right.
    pub fn for_each_cell<'a>(&'a self, block: &'a RowBlock, row: u32, f: &mut dyn FnMut(u16, Cell<'a>)) {
        for index in block.cells_of(row) {
            f(block.cols[index], self.unpack(block, index));
        }
    }

    /// Like `for_each_cell`, but only for the columns from `first` to `last`.
    pub(super) fn for_each_cell_between<'a>(
        &'a self,
        block: &'a RowBlock,
        row: u32,
        (first, last): (u16, u16),
        f: &mut dyn FnMut(u16, Cell<'a>),
    ) {
        let cells = block.cells_of(row);
        let skipped = block.cols[cells.clone()].partition_point(|col| *col < first);
        for index in cells.start + skipped..cells.end {
            if block.cols[index] > last {
                return;
            }

            f(block.cols[index], self.unpack(block, index));
        }
    }

    fn unpack<'a>(&'a self, block: &'a RowBlock, index: usize) -> Cell<'a> {
        let bits = block.values[index].0;
        let data = (bits & DATA) as usize;
        let value = match bits >> 48 {
            KIND_EMPTY => Value::Empty,
            KIND_SHARED => Value::Text(self.strings.get(data)),
            KIND_LOCAL => Value::Text(block.text.get(data)),
            KIND_BOOL => Value::Bool(data != 0),
            KIND_ERROR => Value::Error(ERRORS[data]),
            _ => Value::Number(f64::from_bits(bits)),
        };

        Cell {
            value,
            style: block.styles[index],
        }
    }

    /// The text as Excel shows it, after the number format of the cell.
    pub fn format(&self, cell: &Cell) -> String {
        match cell.value {
            Value::Empty => String::new(),
            Value::Number(number) => self.styles.format(cell.style).number(number, self.date1904),
            Value::Text(text) => self.styles.format(cell.style).text(text),
            Value::Bool(true) => "TRUE".to_string(),
            Value::Bool(false) => "FALSE".to_string(),
            Value::Error(error) => error.to_string(),
        }
    }
}

/// Formats a number with an Excel format code (chart axes).
pub fn format_number(value: f64, code: &str, date1904: bool) -> String {
    let code = clamp_code(code);
    thread_local! {
        static PARSED: RefCell<HashMap<String, NumberFormat>> = RefCell::default();
    }

    PARSED.with_borrow_mut(|parsed| {
        if let Some(format) = parsed.get(code) {
            return format.number(value, date1904);
        }

        if parsed.len() >= 64 {
            parsed.clear();
        }

        let format = NumberFormat::parse(code);
        let text = format.number(value, date1904);
        parsed.insert(code.to_string(), format);

        text
    })
}
