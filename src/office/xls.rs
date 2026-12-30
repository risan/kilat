//! Reads .xls files of Excel 97 to 2003 (BIFF8).

use super::cfb::{Container, Stream, u16_at, u32_at};
use super::color;
use super::file::SharedFile;
use super::sheet::{
    BlockWriter, CellRange, CellStyle, ColumnWidth, HAlign, Layout, PackedValue, SheetEvent, SheetInfo,
    Source, Strings, Styles, Workbook,
};
use super::xlsx::{DEFAULT_COLUMN_WIDTH, DEFAULT_ROW_HEIGHT, FormatTable, color_palette, column_width};
use anyhow::{Context, Result, anyhow, bail};
use std::collections::HashMap;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};

pub const TOO_OLD: &str = "This file is from Excel 95 or older. Save it as .xlsx in Excel first.";
const PASSWORD: &str = "This file is protected with a password. Remove the password in Excel first.";

mod kind {
    pub const FORMULA: u16 = 0x06;
    pub const EOF: u16 = 0x0A;
    pub const DATEMODE: u16 = 0x22;
    pub const FILEPASS: u16 = 0x2F;
    pub const FONT: u16 = 0x31;
    pub const CONTINUE: u16 = 0x3C;
    pub const PANE: u16 = 0x41;
    pub const DEFCOLWIDTH: u16 = 0x55;
    pub const COLINFO: u16 = 0x7D;
    pub const BOUNDSHEET: u16 = 0x85;
    pub const PALETTE: u16 = 0x92;
    pub const STANDARDWIDTH: u16 = 0x99;
    pub const MULRK: u16 = 0xBD;
    pub const MULBLANK: u16 = 0xBE;
    pub const RSTRING: u16 = 0xD6;
    pub const XF: u16 = 0xE0;
    pub const MERGEDCELLS: u16 = 0xE5;
    pub const SST: u16 = 0xFC;
    pub const LABELSST: u16 = 0xFD;
    pub const BLANK: u16 = 0x201;
    pub const NUMBER: u16 = 0x203;
    pub const LABEL: u16 = 0x204;
    pub const BOOLERR: u16 = 0x205;
    pub const STRING: u16 = 0x207;
    pub const ROW: u16 = 0x208;
    pub const DEFAULTROWHEIGHT: u16 = 0x225;
    pub const WINDOW2: u16 = 0x23E;
    pub const RK: u16 = 0x27E;
    pub const FORMAT: u16 = 0x41E;
    pub const BOF: u16 = 0x809;
}

pub struct Book {
    stream: Stream,
    /// Where each sheet starts in the stream.
    offsets: Vec<u32>,
    /// Something of the file is not shown.
    pub incomplete: AtomicBool,
}

struct Font {
    style: CellStyle,
    color: u16,
}

/// The parts of a cell style that need the palette, which comes after them.
struct Format {
    font: usize,
    format: u16,
    style: CellStyle,
    pattern: u32,
    front: u16,
    back: u16,
}

pub fn open(file: SharedFile) -> Result<Workbook> {
    let container = Container::open(file)?;
    if container.stream("EncryptedPackage").is_some() {
        bail!(PASSWORD);
    }

    // Excel 95 has a "Book", but some other programs use that name for the newer format as well.
    let Some(stream) = container.stream("Workbook").or_else(|| container.stream("Book")) else {
        bail!("This is not an Excel file.");
    };

    let mut records = Records::new(stream.clone(), 0)?;
    if records.next()? != Some(kind::BOF) {
        bail!("the workbook is damaged");
    }

    if u16_at(&records.data, 0) != Some(0x0600) {
        bail!(TOO_OLD);
    }

    let mut sheets = Vec::new();
    let mut offsets = Vec::new();
    let mut strings = Strings::default();
    let mut fonts = Vec::new();
    let mut formats = Vec::new();
    let mut codes = HashMap::new();
    let mut palette = color_palette();
    let mut date1904 = false;
    let mut incomplete = true;
    let mut strings_cut = false;
    // An error here still leaves the sheets that were found before it.
    while let Ok(Some(record)) = records.next() {
        let data = &records.data;
        match record {
            kind::EOF => {
                incomplete = false;
                break;
            }
            kind::FILEPASS => bail!(PASSWORD),
            kind::DATEMODE => date1904 = u16_at(data, 0) == Some(1),
            kind::FONT => fonts.extend(read_font(data)),
            kind::XF => formats.extend(read_format(data)),
            kind::FORMAT => {
                let code = Text::new(data, &records.breaks, 2).read(2);
                codes.extend(u16_at(data, 0).zip(code));
            }
            kind::PALETTE => {
                let colors = data.get(2..).unwrap_or(&[]).as_chunks().0;
                for (slot, [red, green, blue, _]) in palette[8..].iter_mut().zip(colors) {
                    *slot = u32::from_be_bytes([0, *red, *green, *blue]);
                }
            }
            kind::BOUNDSHEET => {
                let name = Text::new(data, &records.breaks, 6).read(1);
                // Other types are macros and chart sheets.
                if let (Some(offset), Some(name), Some(0)) = (u32_at(data, 0), name, data.get(5)) {
                    sheets.push(SheetInfo {
                        name,
                        hidden: data[4] & 3 != 0,
                    });
                    offsets.push(offset);
                }
            }
            kind::SST => {
                let mut text = Text::new(data, &records.breaks, 8);
                while text.pos < data.len() {
                    let Some(string) = text.read(2) else {
                        strings_cut = true;
                        break;
                    };

                    strings.push(&string)?;
                }
            }
            _ => {}
        }
    }

    if sheets.is_empty() {
        bail!("the workbook has no sheets");
    }

    strings.shrink();
    Ok(Workbook {
        sheets,
        styles: finish_styles(&fonts, &formats, &codes, &palette),
        strings,
        date1904,
        source: Source::Xls(Book {
            stream,
            offsets,
            incomplete: AtomicBool::new(incomplete || strings_cut),
        }),
    })
}

fn read_font(data: &[u8]) -> Option<Font> {
    let flags = u16_at(data, 2)?;
    Some(Font {
        style: CellStyle {
            bold: u16_at(data, 6)? >= 600,
            italic: flags & 0x02 != 0,
            strike: flags & 0x08 != 0,
            underline: *data.get(10)? != 0,
            ..CellStyle::default()
        },
        color: u16_at(data, 4)?,
    })
}

fn read_format(data: &[u8]) -> Option<Format> {
    let font = usize::from(u16_at(data, 0)?);
    let alignment = *data.get(6)?;
    let borders = u32_at(data, 10)?;
    let colors = u16_at(data, 18)?;

    Some(Format {
        // There is no font with the number 4.
        font: if font > 4 { font - 1 } else { font },
        format: u16_at(data, 2)?,
        style: CellStyle {
            align: match alignment & 7 {
                1 => HAlign::Left,
                2 | 6 | 7 => HAlign::Center,
                3 => HAlign::Right,
                _ => HAlign::General,
            },
            wrap: alignment & 8 != 0,
            borders: [0, 8, 4, 12].map(|shift: u32| borders >> shift & 0xF != 0),
            ..CellStyle::default()
        },
        pattern: u32_at(data, 14)? >> 26,
        front: colors & 0x7F,
        back: colors >> 7 & 0x7F,
    })
}

fn finish_styles(
    fonts: &[Font],
    formats: &[Format],
    codes: &HashMap<u16, String>,
    palette: &[u32; 64],
) -> Styles {
    let mut styles = Styles::new();
    let mut table = FormatTable::default();
    let color_of = |index: u16| palette.get(usize::from(index)).copied();
    for format in formats {
        let mut style = format.style;
        if let Some(font) = fonts.get(format.font) {
            style = CellStyle {
                align: style.align,
                wrap: style.wrap,
                borders: style.borders,
                color: color_of(font.color),
                ..font.style
            };
        }

        let density = match format.pattern {
            0 => None,
            1 => Some(1.0),
            3 => Some(0.75),
            4 | 11..=16 => Some(0.25),
            17 => Some(0.125),
            18 => Some(0.0625),
            _ => Some(0.5),
        };
        style.fill = density.map(|density| {
            let front = color_of(format.front).unwrap_or(0x000000);
            color::mix(color_of(format.back).unwrap_or(0xFFFFFF), front, density)
        });
        styles.cells.push(style);

        let code = codes.get(&format.format).map(String::as_str);
        styles
            .format_of
            .push(table.index(&mut styles.formats, format.format, code));
    }

    styles
}

/// The records of the stream, each joined with the CONTINUE records after it.
struct Records {
    input: BufReader<Stream>,
    data: Vec<u8>,
    /// Where the CONTINUE records start in `data`.
    breaks: Vec<usize>,
    following: Option<(u16, u16)>,
}

impl Records {
    fn new(mut stream: Stream, offset: u32) -> Result<Records> {
        stream.seek(SeekFrom::Start(u64::from(offset)))?;
        let input = BufReader::with_capacity(64 << 10, stream);

        Ok(Records {
            input,
            data: Vec::new(),
            breaks: Vec::new(),
            following: None,
        })
    }

    /// Reads the next record into `data` and returns its type, or None at the end.
    fn next(&mut self) -> Result<Option<u16>> {
        self.data.clear();
        self.breaks.clear();
        let header = match self.following.take() {
            Some(header) => Some(header),
            None => self.read_header()?,
        };
        let Some((kind, len)) = header else {
            return Ok(None);
        };

        self.append(len)?;
        while let Some((following, len)) = self.read_header()? {
            if following != kind::CONTINUE {
                self.following = Some((following, len));
                break;
            }

            self.breaks.push(self.data.len());
            self.append(len)?;
        }

        Ok(Some(kind))
    }

    fn read_header(&mut self) -> Result<Option<(u16, u16)>> {
        let mut header = [0; 4];
        match self.input.read_exact(&mut header) {
            Ok(()) => Ok(u16_at(&header, 0).zip(u16_at(&header, 2))),
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn append(&mut self, len: u16) -> Result<()> {
        let read = self
            .input
            .by_ref()
            .take(u64::from(len))
            .read_to_end(&mut self.data)?;
        if read < usize::from(len) {
            bail!("the file is incomplete");
        }

        Ok(())
    }
}

/// Reads strings from a record.
struct Text<'a> {
    data: &'a [u8],
    breaks: &'a [usize],
    pos: usize,
}

impl<'a> Text<'a> {
    fn new(data: &'a [u8], breaks: &'a [usize], pos: usize) -> Text<'a> {
        Text { data, breaks, pos }
    }

    fn u8(&mut self) -> Option<u8> {
        let value = *self.data.get(self.pos)?;
        self.pos += 1;

        Some(value)
    }

    fn u16(&mut self) -> Option<u16> {
        let value = u16_at(self.data, self.pos)?;
        self.pos += 2;

        Some(value)
    }

    /// Reads a string whose length takes `len_size` bytes. None at the end of the data.
    fn read(&mut self, len_size: usize) -> Option<String> {
        let mut left = if len_size == 1 {
            usize::from(self.u8()?)
        } else {
            usize::from(self.u16()?)
        };
        let flags = self.u8()?;
        let runs = if flags & 8 != 0 {
            usize::from(self.u16()?)
        } else {
            0
        };
        let mut extra = 0;
        if flags & 4 != 0 {
            extra = u32_at(self.data, self.pos)? as usize;
            self.pos += 4;
        }

        let mut wide = flags & 1 != 0;
        let mut units = Vec::with_capacity(left);
        while left > 0 {
            while self.breaks.first().is_some_and(|at| *at < self.pos) {
                self.breaks = &self.breaks[1..];
            }

            let end = self.breaks.first().copied().unwrap_or(self.data.len());
            let part = self.data.get(self.pos..end)?;
            if wide {
                units.extend(
                    part.as_chunks()
                        .0
                        .iter()
                        .take(left)
                        .map(|pair| u16::from_le_bytes(*pair)),
                );
            } else {
                units.extend(part.iter().take(left).map(|byte| u16::from(*byte)));
            }

            let taken = left.min(if wide { part.len() / 2 } else { part.len() });
            left -= taken;
            self.pos += if wide { taken * 2 } else { taken };
            if left > 0 {
                // The text goes on in the next record, which says anew how wide its characters are.
                self.pos = end;
                wide = self.u8()? & 1 != 0;
            }
        }

        self.pos = self.pos.saturating_add(runs * 4).saturating_add(extra);
        Some(
            char::decode_utf16(units)
                .map(|char| char.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect(),
        )
    }
}

impl Book {
    pub fn load_sheet(
        &self,
        workbook: &Workbook,
        index: usize,
        sink: &mut dyn FnMut(SheetEvent) -> bool,
    ) -> Result<()> {
        let offset = *self
            .offsets
            .get(index)
            .ok_or_else(|| anyhow!("the file does not have this sheet"))?;
        let mut writer = BlockWriter::new(sink);

        // The frozen panes and the merged cells come after the cells, so this takes two passes.
        let (layout, merges, in_order) = self.read_layout(offset)?;
        if !in_order {
            writer.allow_disorder();
        }

        if !writer.send(SheetEvent::Layout(layout)) {
            return Ok(());
        }

        if !merges.is_empty() && !writer.send_merges(merges) {
            return Ok(());
        }

        let result = self.read_cells(workbook, offset, &mut writer);
        if !matches!(result, Ok(false)) {
            writer.finish();
        }

        if writer.dropped {
            self.incomplete.store(true, Ordering::Relaxed);
        }

        result.map(|_| ())
    }

    /// Calls `read` for each record of a sheet, but not for those of the charts inside it. It stops
    /// when `read` returns false.
    fn for_each_record(
        &self,
        offset: u32,
        mut read: impl FnMut(u16, &Records) -> Result<bool>,
    ) -> Result<bool> {
        let mut records = Records::new(self.stream.clone(), offset)?;
        if records.next()? != Some(kind::BOF) {
            bail!("the sheet is damaged");
        }

        let mut depth = 1;
        loop {
            let record = records.next()?.context("the sheet is incomplete")?;
            match record {
                kind::BOF => depth += 1,
                kind::EOF if depth == 1 => break,
                kind::EOF => depth -= 1,
                _ if depth > 1 => {}
                _ => {
                    let go_on = read(record, &records)?;
                    if !go_on {
                        return Ok(false);
                    }
                }
            }
        }

        Ok(true)
    }

    /// Returns the layout, the merged cells, and whether the cells are in order.
    fn read_layout(&self, offset: u32) -> Result<(Layout, Vec<CellRange>, bool)> {
        let mut layout = Layout {
            default_width: DEFAULT_COLUMN_WIDTH,
            default_height: DEFAULT_ROW_HEIGHT,
            ..Layout::default()
        };
        let mut merges = Vec::new();
        let mut in_order = true;
        let mut previous = (0, 0);
        let mut frozen = false;
        let mut pane = (0, 0);
        // The second pass reports the errors, after it has shown what it could read.
        let _ = self.for_each_record(offset, |record, records| {
            let data = &records.data;
            let field = |index: usize| u16_at(data, index * 2).unwrap_or(0);
            match record {
                kind::DEFCOLWIDTH => {
                    let width = f32::from(field(0).min(255)) * 7.0 + 5.0;
                    layout.default_width = (width / 8.0).ceil() * 8.0;
                }
                kind::STANDARDWIDTH => layout.default_width = column_width(f32::from(field(0)) / 256.0),
                kind::DEFAULTROWHEIGHT if field(1) > 0 => {
                    layout.default_height = (f32::from(field(1).min(8180)) / 15.0).round();
                }
                kind::COLINFO if layout.columns.len() < 256 && field(0) <= field(1) => {
                    let hidden = field(4) & 1 != 0;
                    layout.columns.push(ColumnWidth {
                        first: field(0).min(255),
                        last: field(1).min(255),
                        width: if hidden {
                            0.0
                        } else {
                            column_width(f32::from(field(2)) / 256.0)
                        },
                    });
                }
                kind::WINDOW2 => {
                    layout.hide_gridlines = field(0) & 0x02 == 0;
                    frozen = field(0) & 0x08 != 0;
                }
                kind::PANE => pane = (field(0), field(1)),
                kind::MERGEDCELLS => {
                    for range in data.get(2..).unwrap_or(&[]).as_chunks::<8>().0 {
                        let field = |index: usize| u16_at(range, index * 2).unwrap_or(0);
                        merges.push(CellRange {
                            first_row: u32::from(field(0).min(field(1))),
                            last_row: u32::from(field(0).max(field(1))),
                            first_col: field(2).min(field(3)).min(255),
                            last_col: field(2).max(field(3)).min(255),
                        });
                    }
                }
                _ if is_cell(record) => {
                    in_order &= (field(0), field(1)) >= previous;
                    previous = (field(0), field(1).saturating_add(1));
                    if matches!(record, kind::MULRK | kind::MULBLANK) {
                        previous.1 = u16_at(data, data.len().saturating_sub(2))
                            .unwrap_or(0)
                            .saturating_add(1);
                    }
                }
                _ => {}
            }

            Ok(true)
        });

        if frozen {
            layout.frozen_cols = pane.0.min(256);
            layout.frozen_rows = u32::from(pane.1);
        }

        Ok((layout, merges, in_order))
    }

    /// Returns false when the receiver wants no more.
    fn read_cells(&self, workbook: &Workbook, offset: u32, writer: &mut BlockWriter) -> Result<bool> {
        // The text result of a formula follows in a record of its own.
        let mut formula = None;
        self.for_each_record(offset, |record, records| {
            let data = &records.data;
            let field = |at: usize| u16_at(data, at).context("the sheet is damaged");
            if record == kind::STRING {
                let text = Text::new(data, &records.breaks, 0).read(2);
                return match formula.take().zip(text) {
                    Some(((row, col, style), text)) => writer.push_text(row, col, style, &text),
                    None => Ok(true),
                };
            }

            if record == kind::ROW && u16_at(data, 12).is_some_and(|flags| flags & 0x20 != 0) {
                writer.hide_row(u32::from(field(0)?));
            }

            if !is_cell(record) {
                return Ok(true);
            }

            let row = u32::from(field(0)?);
            let col = u32::from(field(2)?);
            if matches!(record, kind::MULRK | kind::MULBLANK) {
                let size = if record == kind::MULRK { 6 } else { 2 };
                // The last two bytes hold the last column.
                let cells = data.get(4..data.len() - 2).unwrap_or(&[]).chunks_exact(size);
                for (col, cell) in (col..).zip(cells) {
                    let style = u16_at(cell, 0).unwrap_or(0);
                    let value =
                        u32_at(cell, 2).map_or(PackedValue::EMPTY, |bits| PackedValue::number(rk(bits)));
                    let visible = record == kind::MULRK || workbook.shows_empty(style);
                    if visible && !writer.push(row, col, style, value) {
                        return Ok(false);
                    }
                }

                return Ok(true);
            }

            let style = field(4)?;
            let value = match record {
                kind::BLANK if !workbook.shows_empty(style) => return Ok(true),
                kind::BLANK => PackedValue::EMPTY,
                kind::NUMBER => number_at(data, 6).context("the sheet is damaged")?,
                kind::RK => PackedValue::number(rk(u32_at(data, 6).context("the sheet is damaged")?)),
                kind::LABELSST => {
                    let index = u32_at(data, 6).context("the sheet is damaged")?;
                    if index as usize >= workbook.strings.len() {
                        self.incomplete.store(true, Ordering::Relaxed);
                    }

                    PackedValue::shared(index)
                }
                kind::BOOLERR => match (data.get(6), data.get(7)) {
                    (Some(value), Some(0)) => PackedValue::bool(*value != 0),
                    (Some(code), _) => error_value(*code),
                    _ => return Ok(true),
                },
                kind::FORMULA if data.get(12..14) == Some(&[0xFF, 0xFF]) => match (data[6], data[8]) {
                    (0, _) => {
                        formula = Some((row, col, style));
                        return Ok(true);
                    }
                    (1, value) => PackedValue::bool(value != 0),
                    (2, code) => error_value(code),
                    _ if !workbook.shows_empty(style) => return Ok(true),
                    _ => PackedValue::EMPTY,
                },
                kind::FORMULA => number_at(data, 6).context("the sheet is damaged")?,
                _ => {
                    let text = Text::new(data, &records.breaks, 6).read(2).unwrap_or_default();
                    return writer.push_text(row, col, style, &text);
                }
            };

            Ok(writer.push(row, col, style, value))
        })
    }
}

fn is_cell(record: u16) -> bool {
    matches!(
        record,
        kind::BLANK
            | kind::NUMBER
            | kind::LABEL
            | kind::RSTRING
            | kind::BOOLERR
            | kind::RK
            | kind::LABELSST
            | kind::FORMULA
            | kind::MULRK
            | kind::MULBLANK
    )
}

fn number_at(data: &[u8], at: usize) -> Option<PackedValue> {
    let bytes = data.get(at..at + 8)?.try_into().ok()?;
    Some(PackedValue::number(f64::from_le_bytes(bytes)))
}

/// A number in 30 bits: an integer or the top of a double, and maybe divided by 100.
fn rk(bits: u32) -> f64 {
    let value = if bits & 2 != 0 {
        f64::from(bits as i32 >> 2)
    } else {
        f64::from_bits(u64::from(bits & !3) << 32)
    };

    if bits & 1 != 0 { value / 100.0 } else { value }
}

fn error_value(code: u8) -> PackedValue {
    PackedValue::error(match code {
        0x00 => "#NULL!",
        0x07 => "#DIV/0!",
        0x0F => "#VALUE!",
        0x17 => "#REF!",
        0x1D => "#NAME?",
        0x24 => "#NUM!",
        0x2A => "#N/A",
        0x2B => "#GETTING_DATA",
        _ => "#UNKNOWN!",
    })
}
