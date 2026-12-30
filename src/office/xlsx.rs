//! Reads .xlsx and .xlsm files.

use super::chart;
use super::color::{self, Theme};
use super::file::SharedFile;
use super::numfmt::{self, NumberFormat};
use super::package::{Package, Relations, first_of_kind};
use super::sheet::{
    BlockWriter, CellRange, CellStyle, ColumnWidth, HAlign, Layout, MAX_COLS, MAX_ROWS, PackedValue,
    SheetEvent, SheetInfo, Source, Strings, Styles, Workbook,
};
use super::xml::{self, Nesting, Node, Tree, attribute, local, push_reference};
use anyhow::{Context, Result, anyhow, bail};
use quick_xml::events::{BytesStart, Event};
use std::collections::HashMap;
use std::io::BufRead;

/// Width of a digit in the default font, Calibri 11, at 96 dpi.
const DIGIT_WIDTH: f32 = 7.0;
pub const DEFAULT_COLUMN_WIDTH: f32 = 64.0;
pub const DEFAULT_ROW_HEIGHT: f32 = 20.0;

pub struct Book {
    pub package: Package,
    pub theme: Theme,
    /// Of the workbook. Many sheets can name the same one, so no sheet keeps a copy.
    relations: Relations,
    /// The relationship id of each sheet.
    sheet_ids: Vec<String>,
}

pub fn open(file: SharedFile) -> Result<Workbook> {
    let package = Package::open(file)?;
    let main = package.main_part("xl/workbook.xml");
    if main.ends_with(".bin") {
        bail!("Kilat cannot open .xlsb files. Save the file as .xlsx in Excel first.");
    }

    if !package.has(&main) || main.starts_with("word/") {
        bail!("This is not an Excel file.");
    }

    let tree = package.tree(&main)?;
    let root = tree.root().ok_or_else(|| anyhow!("the workbook is empty"))?;
    let relations = package.relations(&main);
    let date1904 = root.child("workbookPr").and_then(|node| node.attr("date1904"));

    let mut sheets = Vec::new();
    let mut sheet_ids = Vec::new();
    for node in root.child("sheets").into_iter().flat_map(Node::children) {
        sheets.push(SheetInfo {
            name: node.attr("name").unwrap_or("").to_string(),
            hidden: matches!(node.attr("state"), Some("hidden" | "veryHidden")),
        });
        sheet_ids.push(node.attr("id").unwrap_or("").to_string());
    }

    if sheets.is_empty() {
        bail!("the workbook has no sheets");
    }

    let theme = package.related(&relations, "theme");
    let theme = theme.map_or_else(Theme::default, |tree| Theme::read(&tree));
    let styles = package.related(&relations, "styles");
    let styles = styles.map_or_else(Styles::new, |tree| read_styles(&tree, &theme));
    let mut strings = Strings::default();
    if let Some(part) = first_of_kind(&relations, "sharedStrings") {
        // Damaged strings are no reason to hide the numbers.
        let result = package.read(part, |input| read_strings(input, &mut strings));
        if result.is_err() {
            package.mark_incomplete();
        }

        strings.shrink();
    }

    Ok(Workbook {
        sheets,
        styles,
        strings,
        date1904: matches!(date1904, Some("1" | "true")),
        source: Source::Xlsx(Book {
            package,
            theme,
            relations,
            sheet_ids,
        }),
    })
}

fn read_strings(input: impl BufRead, strings: &mut Strings) -> Result<()> {
    let mut reader = xml::reader(input);
    let mut buf = Vec::new();
    let mut text = String::new();
    let mut capture = false;
    let mut phonetic = false;
    // Only an open item is added, or stray end tags would add the same long text again and again.
    let mut in_item = false;
    let mut nesting = Nesting::default();
    loop {
        buf.clear();
        let event = reader.read_event_into(&mut buf)?;
        nesting.see(&event)?;
        match event {
            Event::Start(element) => match element.local_name().as_ref() {
                "si" => {
                    text.clear();
                    in_item = true;
                }
                "t" => capture = !phonetic,
                "rPh" => phonetic = true,
                _ => {}
            },
            Event::End(element) => match element.local_name().as_ref() {
                "si" if in_item => {
                    push_string(strings, &text)?;
                    in_item = false;
                }
                "t" => capture = false,
                "rPh" => phonetic = false,
                _ => {}
            },
            Event::Empty(element) if element.local_name().as_ref() == "si" => strings.push("")?,
            Event::Text(part) if capture => text.push_str(&part.xml10_content()),
            Event::CData(part) if capture => text.push_str(&part),
            Event::GeneralRef(reference) if capture => push_reference(&mut text, &reference),
            Event::Eof => return Ok(()),
            _ => {}
        }
    }
}

fn push_string(strings: &mut Strings, text: &str) -> Result<()> {
    if text.contains("_x") {
        return strings.push(&unescape(text));
    }

    strings.push(text)
}

/// Resolves `_x000D_`, the way Excel writes characters that XML does not allow.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("_x") {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let code = rest.get(2..6).filter(|_| rest.as_bytes().get(6) == Some(&b'_'));
        let char = code
            .and_then(|code| u32::from_str_radix(code, 16).ok())
            .and_then(char::from_u32);
        match char {
            // Excel does not show carriage returns; its line breaks are line feeds.
            Some(char) => {
                out.extend(Some(char).filter(|char| *char != '\r'));
                rest = &rest[7..];
            }
            None => {
                out.push_str("_x");
                rest = &rest[2..];
            }
        }
    }

    out.push_str(rest);
    out
}

fn read_styles(tree: &Tree, theme: &Theme) -> Styles {
    let mut styles = Styles::new();
    let Some(root) = tree.root() else {
        return styles;
    };

    let list = |name: &str| root.child(name).into_iter().flat_map(Node::children);
    let mut palette = color_palette();
    let custom = root
        .child("colors")
        .and_then(|colors| colors.child("indexedColors"));
    for (slot, node) in palette
        .iter_mut()
        .zip(custom.into_iter().flat_map(Node::children))
    {
        *slot = node.attr("rgb").and_then(color::parse_hex).unwrap_or(*slot);
    }

    let colors = Colors { theme, palette };
    let fonts: Vec<CellStyle> = list("fonts").map(|font| read_font(font, &colors)).collect();
    let fills: Vec<Option<u32>> = list("fills").map(|fill| read_fill(fill, &colors)).collect();
    let borders: Vec<[bool; 4]> = list("borders").map(read_border).collect();
    let codes: HashMap<u16, &str> = list("numFmts")
        .filter_map(|node| Some((node.number("numFmtId")?, node.attr("formatCode")?)))
        .collect();

    let mut formats = FormatTable::default();
    for node in list("cellXfs").take(usize::from(u16::MAX)) {
        let index = |name: &str| node.number::<usize>(name).unwrap_or(0);
        let alignment = node.child("alignment");
        let font = fonts.get(index("fontId")).copied().unwrap_or_default();
        styles.cells.push(CellStyle {
            fill: fills.get(index("fillId")).copied().flatten(),
            borders: borders.get(index("borderId")).copied().unwrap_or_default(),
            align: match alignment.and_then(|node| node.attr("horizontal")) {
                Some("left") => HAlign::Left,
                Some("center" | "centerContinuous" | "distributed") => HAlign::Center,
                Some("right") => HAlign::Right,
                _ => HAlign::General,
            },
            wrap: matches!(
                alignment.and_then(|node| node.attr("wrapText")),
                Some("1" | "true")
            ),
            ..font
        });

        let id = node.number::<u16>("numFmtId").unwrap_or(0);
        let code = codes.get(&id).copied();
        styles
            .format_of
            .push(formats.index(&mut styles.formats, id, code));
    }

    styles
}

/// Maps the format ids of a file to parsed formats.
#[derive(Default)]
pub struct FormatTable {
    known: HashMap<u16, u16>,
}

impl FormatTable {
    pub fn index(&mut self, formats: &mut Vec<NumberFormat>, id: u16, code: Option<&str>) -> u16 {
        *self.known.entry(id).or_insert_with(|| {
            formats.push(NumberFormat::parse(code.unwrap_or_else(|| numfmt::builtin(id))));
            (formats.len() - 1) as u16
        })
    }
}

struct Colors<'a> {
    theme: &'a Theme,
    palette: [u32; 64],
}

impl Colors<'_> {
    /// None for an automatic colour.
    fn read(&self, node: Node) -> Option<u32> {
        let tint = node.number("tint").unwrap_or(0.0);
        let color = if let Some(rgb) = node.attr("rgb") {
            color::parse_hex(rgb)?
        } else if let Some(index) = node.number::<usize>("theme") {
            // Spreadsheets count light 1 before dark 1, and light 2 before dark 2.
            let slot = if index < 4 { index ^ 1 } else { index };
            *self.theme.colors.get(slot)?
        } else {
            *self.palette.get(node.number::<usize>("indexed")?)?
        };

        Some(color::tint(color, tint))
    }
}

fn read_font(font: Node, colors: &Colors) -> CellStyle {
    let color = font.child("color").filter(|color| {
        // Dark 1 is the normal text colour, which the window chooses.
        !(color.attr("theme") == Some("1") && color.number("tint").unwrap_or(0.0) == 0.0)
    });

    CellStyle {
        bold: font.flag("b").unwrap_or(false),
        italic: font.flag("i").unwrap_or(false),
        underline: font.flag("u").unwrap_or(false),
        strike: font.flag("strike").unwrap_or(false),
        color: color.and_then(|color| colors.read(color)),
        ..CellStyle::default()
    }
}

fn read_fill(fill: Node, colors: &Colors) -> Option<u32> {
    if let Some(gradient) = fill.child("gradientFill") {
        return colors.read(gradient.find("color")?);
    }

    let pattern = fill.child("patternFill")?;
    let front = pattern.child("fgColor").and_then(|color| colors.read(color));
    let back = pattern.child("bgColor").and_then(|color| colors.read(color));
    let density = match pattern.attr("patternType")? {
        "none" => return None,
        "solid" => return front,
        "gray0625" => 0.0625,
        "gray125" => 0.125,
        "lightGray" => 0.25,
        "darkGray" => 0.75,
        name if name.starts_with("light") => 0.25,
        name if name.starts_with("dark") => 0.5,
        _ => 0.5,
    };

    Some(color::mix(back.unwrap_or(0xFFFFFF), front.unwrap_or(0), density))
}

fn read_border(border: Node) -> [bool; 4] {
    let visible = |names: [&str; 2]| {
        let edge = border.children().find(|edge| names.contains(&edge.name()));
        edge.and_then(|edge| edge.attr("style"))
            .is_some_and(|style| style != "none")
    };

    [
        visible(["left", "start"]),
        visible(["top", "top"]),
        visible(["right", "end"]),
        visible(["bottom", "bottom"]),
    ]
}

/// The 64 indexed colours, unless the file has its own.
pub fn color_palette() -> [u32; 64] {
    let standard = [
        0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000, 0x008000,
        0x000080, 0x808000, 0x800080, 0x008080, 0xC0C0C0, 0x808080, 0x9999FF, 0x993366, 0xFFFFCC, 0xCCFFFF,
        0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF, 0x000080, 0xFF00FF, 0xFFFF00, 0x00FFFF, 0x800080, 0x800000,
        0x008080, 0x0000FF, 0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99, 0x99CCFF, 0xFF99CC, 0xCC99FF, 0xFFCC99,
        0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900, 0xFF6600, 0x666699, 0x969696, 0x003366, 0x339966,
        0x003300, 0x333300, 0x993300, 0x993366, 0x333399, 0x333333,
    ];
    let mut palette = [0; 64];
    // The first eight colours are there twice.
    palette[..8].copy_from_slice(&standard[..8]);
    palette[8..].copy_from_slice(&standard);

    palette
}

/// Column width in pixels from the width in characters.
pub fn column_width(characters: f32) -> f32 {
    ((characters.clamp(0.0, 255.0) * 256.0 + 18.0) / 256.0 * DIGIT_WIDTH).trunc()
}

/// A cell or range such as `B2:C5`, `$A:$A` or `3:3`.
pub fn parse_range(text: &str) -> Option<CellRange> {
    let (first, last) = text.split_once(':').unwrap_or((text, text));
    let (first_row, first_col) = parse_corner(first)?;
    let (last_row, last_col) = parse_corner(last)?;
    let rows = (first_row.unwrap_or(0), last_row.unwrap_or(MAX_ROWS - 1));
    let cols = (first_col.unwrap_or(0), last_col.unwrap_or(MAX_COLS - 1));

    Some(CellRange {
        first_row: rows.0.min(rows.1),
        first_col: cols.0.min(cols.1) as u16,
        last_row: rows.0.max(rows.1),
        last_col: cols.0.max(cols.1) as u16,
    })
}

/// Zero-based row and column. A whole column has no row, a whole row no column.
fn parse_corner(text: &str) -> Option<(Option<u32>, Option<u32>)> {
    let text = text.trim().strip_prefix('$').unwrap_or(text.trim());
    let letters = text.bytes().take_while(u8::is_ascii_alphabetic).count();
    let digits = text[letters..].strip_prefix('$').unwrap_or(&text[letters..]);
    let col = if letters == 0 {
        None
    } else {
        Some(column_of(text)?)
    };
    let row = if digits.is_empty() {
        None
    } else {
        Some(digits.parse::<u32>().ok()?.checked_sub(1)?)
    };
    if (row, col) == (None, None) || row.is_some_and(|row| row >= MAX_ROWS) {
        return None;
    }

    Some((row, col))
}

/// Zero-based column of a cell name such as `AB12`.
fn column_of(name: &str) -> Option<u32> {
    let mut col = 0;
    for letter in name.bytes().take_while(u8::is_ascii_alphabetic) {
        col = col * 26 + u32::from(letter.to_ascii_uppercase() - b'A') + 1;
        if col > MAX_COLS {
            return None;
        }
    }

    col.checked_sub(1)
}

/// The attributes of a cell, whose values never hold references. This runs for every cell, and is
/// much faster than the general way.
fn plain_attributes(raw: &str) -> impl Iterator<Item = (&str, &str)> {
    let bytes = raw.as_bytes();
    let mut at = 0;
    std::iter::from_fn(move || {
        let name = at;
        let equals = name + bytes[name..].iter().position(|byte| *byte == b'=')?;
        let open = equals
            + bytes[equals..]
                .iter()
                .position(|byte| matches!(byte, b'"' | b'\''))?;
        let close = open + 1 + bytes[open + 1..].iter().position(|byte| *byte == bytes[open])?;
        at = close + 1;

        Some((raw[name..equals].trim_ascii(), &raw[open + 1..close]))
    })
}

#[derive(Clone, Copy, PartialEq)]
enum CellKind {
    Number,
    Shared,
    Text,
    Bool,
    Error,
    Date,
}

/// The sheet while it is read, one event at a time.
struct SheetReader<'a, 'b> {
    workbook: &'a Workbook,
    writer: BlockWriter<'b>,
    layout: Layout,
    merges: Vec<CellRange>,
    drawing: Option<String>,
    /// A cell refers to a shared string that is not there.
    missing_text: bool,
    in_data: bool,
    in_cell: bool,
    row: u32,
    next_row: u32,
    col: u32,
    next_col: u32,
    style: u16,
    kind: CellKind,
    text: String,
}

impl Book {
    pub fn load_sheet(
        &self,
        workbook: &Workbook,
        index: usize,
        sink: &mut dyn FnMut(SheetEvent) -> bool,
    ) -> Result<()> {
        let part = self.part(index);
        let part = part.ok_or_else(|| anyhow!("the file does not have this sheet"))?;
        let Some(drawing) = self.stream(workbook, part, sink)? else {
            return Ok(());
        };

        let relations: Relations = self.package.relations(part);
        let Some(relation) = relations.get(&drawing) else {
            self.package.mark_incomplete();
            return Ok(());
        };

        let charts = chart::read(self, workbook, &relation.target);
        if !charts.is_empty() {
            sink(SheetEvent::Charts(charts));
        }

        Ok(())
    }

    /// The part of a sheet, unless the file does not have it.
    pub fn part(&self, index: usize) -> Option<&str> {
        let relation = self.relations.get(self.sheet_ids.get(index)?)?;
        Some(&relation.target)
    }

    /// Sends only the cells of a sheet.
    pub fn stream_rows(
        &self,
        workbook: &Workbook,
        index: usize,
        sink: &mut dyn FnMut(SheetEvent) -> bool,
    ) -> Result<()> {
        let part = self.part(index).context("the file does not have this sheet")?;
        self.stream(workbook, part, sink)?;
        Ok(())
    }

    /// Sends everything but the charts. Returns the id of the drawing, unless the receiver stopped.
    fn stream(
        &self,
        workbook: &Workbook,
        part: &str,
        sink: &mut dyn FnMut(SheetEvent) -> bool,
    ) -> Result<Option<String>> {
        let mut sheet = SheetReader {
            workbook,
            writer: BlockWriter::new(sink),
            layout: Layout {
                default_width: DEFAULT_COLUMN_WIDTH,
                default_height: DEFAULT_ROW_HEIGHT,
                ..Layout::default()
            },
            merges: Vec::new(),
            drawing: None,
            missing_text: false,
            in_data: false,
            in_cell: false,
            row: 0,
            next_row: 0,
            col: 0,
            next_col: 0,
            style: 0,
            kind: CellKind::Number,
            text: String::new(),
        };

        let result = self.package.read(part, |input| sheet.read(input));
        // Of a damaged sheet, what was read still counts.
        let merges = std::mem::take(&mut sheet.merges);
        let stopped = matches!(result, Ok(false))
            || !sheet.writer.finish()
            || !(merges.is_empty() || sheet.writer.send_merges(merges));
        if sheet.missing_text || sheet.writer.dropped {
            self.package.mark_incomplete();
        }

        result?;

        Ok(sheet.drawing.filter(|_| !stopped))
    }
}

impl SheetReader<'_, '_> {
    /// Returns false when the receiver wants no more.
    fn read(&mut self, input: impl BufRead) -> Result<bool> {
        let mut reader = xml::reader(input);
        let mut buf = Vec::with_capacity(4096);
        let mut capture = false;
        let mut phonetic = false;
        let mut layout_sent = false;
        let mut nesting = Nesting::default();
        loop {
            buf.clear();
            let event = reader.read_event_into(&mut buf)?;
            nesting.see(&event)?;
            match event {
                Event::Start(element) if self.in_data => match local(element.name().as_ref()) {
                    "c" => self.start_cell(&element),
                    "v" => capture = true,
                    "t" => capture = !phonetic,
                    "row" => self.start_row(&element),
                    "rPh" => phonetic = true,
                    _ => {}
                },
                Event::End(element) if self.in_data => match local(element.name().as_ref()) {
                    "c" => {
                        if !self.finish_cell()? {
                            return Ok(false);
                        }
                    }
                    "v" | "t" => capture = false,
                    "rPh" => phonetic = false,
                    "sheetData" => self.in_data = false,
                    _ => {}
                },
                Event::Text(text) if capture => self.text.push_str(&text.xml10_content()),
                Event::CData(text) if capture => self.text.push_str(&text),
                Event::GeneralRef(reference) if capture => push_reference(&mut self.text, &reference),
                Event::Empty(element) if self.in_data => match local(element.name().as_ref()) {
                    "c" => {
                        self.start_cell(&element);
                        if !self.finish_cell()? {
                            return Ok(false);
                        }
                    }
                    "row" => self.start_row(&element),
                    _ => {}
                },
                event @ (Event::Start(_) | Event::Empty(_)) => {
                    let has_content = matches!(event, Event::Start(_));
                    let (Event::Start(element) | Event::Empty(element)) = event else {
                        continue;
                    };

                    if element.local_name().as_ref() == "sheetData" {
                        self.in_data = has_content;
                        layout_sent = true;
                        if !self
                            .writer
                            .send(SheetEvent::Layout(std::mem::take(&mut self.layout)))
                        {
                            return Ok(false);
                        }
                    } else {
                        self.read_setting(&element);
                    }
                }
                Event::Eof if self.in_data => bail!("the sheet is incomplete"),
                Event::Eof => break,
                _ => {}
            }
        }

        // A chart sheet has no cells.
        if !layout_sent {
            return Ok(self
                .writer
                .send(SheetEvent::Layout(std::mem::take(&mut self.layout))));
        }

        Ok(true)
    }

    fn start_row(&mut self, element: &BytesStart) {
        let mut number = None;
        let mut hidden = false;
        for (name, value) in plain_attributes(element.attributes_raw()) {
            match name {
                "r" => number = value.trim().parse::<u32>().ok(),
                "hidden" => hidden |= matches!(value, "1" | "true"),
                "ht" => hidden |= value.trim().parse() == Ok(0.0),
                _ => {}
            }
        }

        self.row = number
            .and_then(|number| number.checked_sub(1))
            .unwrap_or(self.next_row);
        self.next_row = self.row.saturating_add(1);
        self.next_col = 0;
        if hidden {
            self.writer.hide_row(self.row);
        }
    }

    fn start_cell(&mut self, element: &BytesStart) {
        self.in_cell = true;
        self.col = self.next_col;
        self.style = 0;
        self.kind = CellKind::Number;
        self.text.clear();
        for (name, value) in plain_attributes(element.attributes_raw()) {
            match name {
                "r" => self.col = column_of(value).unwrap_or(self.next_col),
                "s" => self.style = value.parse().unwrap_or(0),
                "t" => {
                    self.kind = match value {
                        "s" => CellKind::Shared,
                        "str" | "inlineStr" => CellKind::Text,
                        "b" => CellKind::Bool,
                        "e" => CellKind::Error,
                        "d" => CellKind::Date,
                        _ => CellKind::Number,
                    }
                }
                _ => {}
            }
        }

        self.next_col = self.col.saturating_add(1);
    }

    /// Returns false when the receiver wants no more.
    fn finish_cell(&mut self) -> Result<bool> {
        // A second end tag would do the work of the cell again.
        if !std::mem::take(&mut self.in_cell) {
            return Ok(true);
        }

        let text = self.text.trim_ascii();
        let value = match self.kind {
            _ if self.text.is_empty() => {
                if !self.workbook.shows_empty(self.style) {
                    return Ok(true);
                }

                Some(PackedValue::EMPTY)
            }
            CellKind::Number => text.parse().ok().map(PackedValue::number),
            CellKind::Shared => {
                let index = text.parse::<u32>().ok();
                self.missing_text |= index.is_none_or(|index| index as usize >= self.workbook.strings.len());
                index.map(PackedValue::shared)
            }
            CellKind::Bool => Some(PackedValue::bool(matches!(text, "1" | "true"))),
            CellKind::Error => Some(PackedValue::error(text)),
            CellKind::Date => numfmt::parse_iso_date(text).map(|days| {
                PackedValue::number(if self.workbook.date1904 {
                    days - 1462.0
                } else {
                    days
                })
            }),
            CellKind::Text => None,
        };

        if let Some(value) = value {
            return Ok(self.writer.push(self.row, self.col, self.style, value));
        }

        if self.text.contains("_x") {
            self.text = unescape(&self.text);
        }

        self.writer.push_text(self.row, self.col, self.style, &self.text)
    }

    /// Everything outside of the cells.
    fn read_setting(&mut self, element: &BytesStart) {
        let number = |name: &str| attribute(element, name)?.trim().parse::<f32>().ok();
        let on = |name: &str| matches!(attribute(element, name).as_deref(), Some("1" | "true"));
        match element.local_name().as_ref() {
            "sheetView" => {
                self.layout.hide_gridlines = matches!(
                    attribute(element, "showGridLines").as_deref(),
                    Some("0" | "false")
                );
            }
            "pane" if attribute(element, "state").is_some_and(|state| state.starts_with("frozen")) => {
                self.layout.frozen_rows = number("ySplit").unwrap_or(0.0).clamp(0.0, MAX_ROWS as f32) as u32;
                self.layout.frozen_cols = number("xSplit").unwrap_or(0.0).clamp(0.0, MAX_COLS as f32) as u16;
            }
            "sheetFormatPr" => {
                if let Some(width) = number("defaultColWidth") {
                    self.layout.default_width = column_width(width);
                } else if let Some(characters) = number("baseColWidth") {
                    // Excel rounds up to a multiple of eight pixels.
                    let width = characters.clamp(0.0, 255.0) * DIGIT_WIDTH + 5.0;
                    self.layout.default_width = (width / 8.0).ceil() * 8.0;
                }

                if let Some(points) = number("defaultRowHeight").filter(|points| *points > 0.0) {
                    self.layout.default_height = (points.min(409.0) * 4.0 / 3.0).round();
                }
            }
            "col" if self.layout.columns.len() < MAX_COLS as usize => {
                let first = number("min").unwrap_or(1.0) as u32;
                let last = number("max").unwrap_or(0.0).min(MAX_COLS as f32) as u32;
                if first == 0 || last < first {
                    return;
                }

                let width = number("width").map_or(self.layout.default_width, column_width);
                self.layout.columns.push(ColumnWidth {
                    first: (first - 1) as u16,
                    last: (last - 1) as u16,
                    width: if on("hidden") { 0.0 } else { width },
                });
            }
            "mergeCell" => {
                self.merges
                    .extend(attribute(element, "ref").and_then(|range| parse_range(&range)));
            }
            "drawing" => self.drawing = attribute(element, "id").map(|id| id.into_owned()),
            _ => {}
        }
    }
}
