//! One model for .xlsx, .xlsm and .xls, filled by streaming readers.

use anyhow::Result;
use std::path::Path;

pub struct Workbook {}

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
pub struct RowBlock {}

impl RowBlock {
    /// First and last row (zero-based) that this block holds.
    pub fn rows(&self) -> (u32, u32) {
        todo!()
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

/// What a sheet sends while it loads, in file order.
pub enum SheetEvent {
    Layout(Layout),
    Rows(RowBlock),
    Merges(Vec<CellRange>),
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
    pub x_title: String,
    pub y_title: String,
    pub legend: Option<LegendPos>,
    /// Number format code of the value axis, such as `0%`.
    pub value_format: String,
    pub plots: Vec<Plot>,
}

impl Workbook {
    /// Reads the sheet list, styles and shared strings. The file type comes from the content.
    pub fn open(_path: &Path) -> Result<Workbook> {
        todo!()
    }

    pub fn sheets(&self) -> &[SheetInfo] {
        todo!()
    }

    /// Streams one sheet. Return false from `sink` to stop early.
    pub fn load_sheet(&self, _index: usize, _sink: &mut dyn FnMut(SheetEvent) -> bool) -> Result<()> {
        todo!()
    }

    pub fn style(&self, _style: u16) -> &CellStyle {
        todo!()
    }

    pub fn cell<'a>(&'a self, _block: &'a RowBlock, _row: u32, _col: u16) -> Option<Cell<'a>> {
        todo!()
    }

    /// Calls `f` for each stored cell of `row`, left to right.
    pub fn for_each_cell<'a>(&'a self, _block: &'a RowBlock, _row: u32, _f: &mut dyn FnMut(u16, Cell<'a>)) {
        todo!()
    }

    /// The text as Excel shows it, after the number format of the cell.
    pub fn format(&self, _cell: &Cell) -> String {
        todo!()
    }
}

/// Formats a number with an Excel format code (chart axes).
pub fn format_number(_value: f64, _code: &str) -> String {
    todo!()
}
