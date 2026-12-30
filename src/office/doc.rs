//! Reads the text of .doc files of Word 97 and later, without any formatting.

use super::cfb::{Container, u16_at, u32_at};
use super::file::SharedFile;
use super::word::{
    Block, Document, Inline, MAX_ITEMS, MAX_TEXT, Paragraph, TOO_LARGE, TextStyle, UNREADABLE,
};
use anyhow::{Context, Result, bail};
use std::io::{Read, Seek, SeekFrom};

const PASSWORD: &str = "This file is protected with a password. Remove the password in Word first.";
const DAMAGED: &str = "the document is damaged";
/// The `fib` starts the main stream; the offset of the piece table is the last field used here.
const FIB_SIZE: u64 = 0x1AA;

/// A run of text in the main stream.
struct Piece {
    chars: usize,
    offset: u64,
    /// One byte per character, in the Western code page.
    compressed: bool,
}

pub fn open(file: SharedFile) -> Result<Document> {
    let container = Container::open(file)?;
    if container.stream("EncryptedPackage").is_some() {
        bail!(PASSWORD);
    }

    let Some(mut main) = container.stream("WordDocument") else {
        bail!("This is not a Word document.");
    };

    let mut fib = Vec::new();
    main.by_ref().take(FIB_SIZE).read_to_end(&mut fib)?;
    let magic = u16_at(&fib, 0).context(DAMAGED)?;
    let version = u16_at(&fib, 2).context(DAMAGED)?;
    if magic != 0xA5EC || version < 0xC1 {
        bail!("This file is from Word 95 or older. Save it as .docx in Word first.");
    }

    let flags = u16_at(&fib, 0x0A).context(DAMAGED)?;
    if flags & 0x0100 != 0 {
        bail!(PASSWORD);
    }

    let table_name = if flags & 0x0200 != 0 { "1Table" } else { "0Table" };
    let mut table = container.stream(table_name).context(DAMAGED)?;
    let length = u32_at(&fib, 0x4C).context(DAMAGED)? as usize;
    let clx_offset = u32_at(&fib, 0x1A2).context(DAMAGED)?;
    let clx_size = u32_at(&fib, 0x1A6).context(DAMAGED)?;
    table.seek(SeekFrom::Start(u64::from(clx_offset)))?;
    let mut clx = Vec::new();
    table.take(u64::from(clx_size)).read_to_end(&mut clx)?;

    let mut cleaner = Cleaner::default();
    let mut left = length.min(MAX_TEXT);
    let mut cut = false;
    let mut bytes = Vec::new();
    for piece in read_pieces(&clx).context(DAMAGED)? {
        let chars = piece.chars.min(left);
        let size = if piece.compressed { chars } else { chars * 2 };
        bytes.clear();
        main.seek(SeekFrom::Start(piece.offset))?;
        main.by_ref().take(size as u64).read_to_end(&mut bytes)?;
        cut |= bytes.len() < size;
        left -= chars;
        if piece.compressed {
            cleaner.add(&encoding_rs::WINDOWS_1252.decode_without_bom_handling(&bytes).0);
        } else {
            cleaner.add(&encoding_rs::UTF_16LE.decode_without_bom_handling(&bytes).0);
        }

        if left == 0 || cleaner.is_full() {
            break;
        }
    }

    // The text ends with a paragraph mark, unless it was cut off.
    if !cleaner.text.is_empty() || !cleaner.content.is_empty() {
        cleaner.end_paragraph();
    }

    let warning = if length > MAX_TEXT || cleaner.is_full() {
        Some(TOO_LARGE)
    } else if cut || left > 0 {
        Some(UNREADABLE)
    } else {
        None
    };

    Ok(Document {
        blocks: cleaner.blocks,
        images: Vec::new(),
        text_width: 468.0,
        warning: warning.map(str::to_owned),
    })
}

fn read_pieces(clx: &[u8]) -> Option<Vec<Piece>> {
    let mut at = 0;
    // Property changes come before the piece table.
    while *clx.get(at)? == 1 {
        at += 3 + usize::from(u16_at(clx, at + 1)?);
    }

    if *clx.get(at)? != 2 {
        return None;
    }

    let size = u32_at(clx, at + 1)? as usize;
    let table = &clx[at + 5..];
    let table = &table[..size.min(table.len())];
    let count = table.len().checked_sub(4)? / 12;
    let pieces = (0..count).filter_map(|index| {
        let start = u32_at(table, index * 4)?;
        let end = u32_at(table, index * 4 + 4)?;
        let place = u32_at(table, (count + 1) * 4 + index * 8 + 2)?;
        let compressed = place & 0x4000_0000 != 0;
        let offset = u64::from(place & 0x3FFF_FFFF);

        Some(Piece {
            chars: end.checked_sub(start)? as usize,
            offset: if compressed { offset / 2 } else { offset },
            compressed,
        })
    });

    Some(pieces.collect())
}

/// Turns the raw characters into paragraphs.
#[derive(Default)]
struct Cleaner {
    blocks: Vec<Block>,
    content: Vec<Inline>,
    text: String,
    /// For each open field, whether its result has started.
    fields: Vec<bool>,
    /// Fields that are still in their code, which is not shown.
    codes: usize,
    last_was_cell: bool,
    items: usize,
}

impl Cleaner {
    fn is_full(&self) -> bool {
        self.items >= MAX_ITEMS
    }

    fn add(&mut self, text: &str) {
        for char in text.chars() {
            if self.is_full() {
                return;
            }

            match char {
                '\x13' => {
                    self.fields.push(false);
                    self.codes += 1;
                }
                '\x14' => {
                    if let Some(started) = self.fields.last_mut().filter(|started| !**started) {
                        *started = true;
                        self.codes -= 1;
                    }
                }
                '\x15' => {
                    if self.fields.pop() == Some(false) {
                        self.codes -= 1;
                    }
                }
                _ if self.codes > 0 => {}
                '\r' => self.end_paragraph(),
                // The end of a cell. A second one in a row ends the table row.
                '\x07' if self.last_was_cell => {
                    self.content.pop();
                    self.end_paragraph();
                }
                '\x07' => {
                    self.push(Inline::Tab);
                    self.last_was_cell = true;
                    continue;
                }
                '\t' => self.push(Inline::Tab),
                '\x0B' => self.push(Inline::LineBreak),
                '\x0C' => {
                    if !self.text.is_empty() || !self.content.is_empty() {
                        self.end_paragraph();
                    }

                    self.items += 1;
                    self.blocks.push(Block::PageBreak);
                }
                '\x1E' => self.text.push('-'),
                // Marks of pictures, notes and optional hyphens.
                '\0'..='\x1F' => {}
                _ => self.text.push(char),
            }

            self.last_was_cell = false;
        }
    }

    fn push(&mut self, inline: Inline) {
        self.end_text();
        self.items += 1;
        self.content.push(inline);
    }

    fn end_text(&mut self) {
        if !self.text.is_empty() {
            let text = std::mem::take(&mut self.text);
            self.items += 1;
            self.content.push(Inline::Text {
                text,
                style: TextStyle::default(),
                link: None,
            });
        }
    }

    fn end_paragraph(&mut self) {
        self.end_text();
        self.items += 1;
        self.blocks.push(Block::Paragraph(Paragraph {
            content: std::mem::take(&mut self.content),
            line_spacing: 1.0,
            ..Paragraph::default()
        }));
    }
}
