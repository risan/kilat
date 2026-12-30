//! Word documents as a flat list of paragraphs and tables, with all styles already applied.

use super::file::SharedFile;
use super::{cfb, doc, docx};
use anyhow::{Result, bail};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

/// Paragraphs, cells and pieces of text. No real document comes near it.
pub(super) const MAX_ITEMS: usize = 1_000_000;
/// Bytes. Word itself allows 32 MB of text.
pub(super) const MAX_TEXT: usize = 64 << 20;
pub(super) const UNREADABLE: &str = "Part of this document could not be read.";
pub(super) const TOO_LARGE: &str = "This document is too large to show completely.";

/// Lengths are in points (1/72 inch).
#[derive(Clone, Debug)]
pub struct Document {
    pub blocks: Vec<Block>,
    /// Encoded image files (PNG, JPEG, ...), referred to by `Inline::Image`.
    pub images: Vec<Arc<[u8]>>,
    /// Page width without the margins.
    pub text_width: f32,
    /// A sentence for the reader when something is missing.
    pub warning: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Block {
    Paragraph(Paragraph),
    Table(Table),
    PageBreak,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Clone, Debug, Default)]
pub struct Paragraph {
    pub content: Vec<Inline>,
    pub align: Align,
    pub indent_left: f32,
    pub indent_right: f32,
    /// Added to `indent_left` on the first line; negative for a hanging indent.
    pub indent_first: f32,
    pub space_before: f32,
    pub space_after: f32,
    /// Multiple of the font's line height.
    pub line_spacing: f32,
    /// "•" or "1.2.", already counted.
    pub marker: Option<String>,
    /// The text style of the marker.
    pub marker_style: TextStyle,
    /// 1 to 6 for headings (title counts as 1), 0 for text.
    pub heading: u8,
    pub shade: Option<u32>,
}

#[derive(Clone, Debug)]
pub enum Inline {
    Text {
        text: String,
        style: TextStyle,
        link: Option<Arc<str>>,
    },
    Tab,
    LineBreak,
    Image {
        image: usize,
        width: f32,
        height: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// 0xRRGGBB; None for automatic.
    pub color: Option<u32>,
    pub highlight: Option<u32>,
    /// -1 subscript, 1 superscript, 0 normal.
    pub script: i8,
    pub monospace: bool,
    pub serif: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            size: 11.0,
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            color: None,
            highlight: None,
            script: 0,
            monospace: false,
            serif: false,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Table {
    /// Column widths.
    pub columns: Vec<f32>,
    pub rows: Vec<Vec<TableCell>>,
    pub borders: bool,
}

#[derive(Clone, Debug, Default)]
pub struct TableCell {
    pub blocks: Vec<Block>,
    pub col_span: u16,
    /// True for a cell that continues the one above it (vertical merge).
    pub merged_above: bool,
    pub shade: Option<u32>,
}

/// Reads .docx and, as plain paragraphs, the older .doc. The file type comes from the content.
pub fn open(path: &Path) -> Result<Document> {
    let mut file = SharedFile::open(path)?;
    let mut start = Vec::new();
    file.by_ref().take(8).read_to_end(&mut start)?;
    file.seek(SeekFrom::Start(0))?;

    if start.starts_with(b"PK") {
        return docx::open(file);
    }

    if start == cfb::SIGNATURE {
        return doc::open(file);
    }

    if start.starts_with(b"{\\rtf") {
        bail!("This is an RTF file, not a Word document. Save it as .docx in Word first.");
    }

    bail!("This is not a Word document.");
}
