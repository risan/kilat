//! Styles of .docx files: properties that are partly set, and how they add up.

use super::color::{self, Theme};
use super::docx::{heading_of, read_align, twips};
use super::word::{Align, Paragraph};
use super::xml::{Node, Tree};
use std::collections::HashMap;

/// Longer chains of styles are not real, or go in circles.
const MAX_CHAIN: usize = 32;
/// The parts of a table style that are used. A style inherits those of the ones below it, so other
/// names would be copied into each style.
const TABLE_PARTS: [&str; 6] = [
    "band1Horz",
    "band2Horz",
    "firstCol",
    "lastCol",
    "firstRow",
    "lastRow",
];

#[derive(Clone, Copy)]
pub struct FontKind {
    pub monospace: bool,
    pub serif: bool,
}

/// Outer None: not set. Inner None: set to automatic or none.
#[derive(Clone, Copy, Default)]
pub struct RunProps {
    pub size: Option<f32>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub color: Option<Option<u32>>,
    pub highlight: Option<Option<u32>>,
    pub script: Option<i8>,
    pub font: Option<FontKind>,
    pub caps: Option<bool>,
    pub hidden: Option<bool>,
}

#[derive(Clone, Copy)]
pub enum LineRule {
    /// A multiple of the line height.
    Auto,
    Exact,
    AtLeast,
}

#[derive(Clone, Copy, Default)]
pub struct ParaProps {
    pub align: Option<Align>,
    pub left: Option<f32>,
    pub right: Option<f32>,
    pub first: Option<f32>,
    pub before: Option<f32>,
    pub after: Option<f32>,
    pub line: Option<(f32, LineRule)>,
    pub shade: Option<Option<u32>>,
    pub contextual: Option<bool>,
    pub page_break_before: Option<bool>,
    pub outline: Option<u8>,
    /// The list, 0 for none, and the level in it.
    pub number: Option<u32>,
    pub level: Option<usize>,
}

#[derive(Clone, Copy, Default)]
pub struct TableProps {
    pub shade: Option<u32>,
    pub run: RunProps,
    pub para: ParaProps,
}

#[derive(Clone, Default)]
pub struct TableStyle {
    pub borders: bool,
    whole: TableProps,
    /// For the first row and the like.
    parts: HashMap<&'static str, TableProps>,
}

#[derive(Clone, Default)]
pub struct Style {
    pub run: RunProps,
    pub para: ParaProps,
    pub heading: u8,
}

#[derive(Default)]
pub struct StyleSheet {
    pub run_defaults: RunProps,
    pub para_defaults: ParaProps,
    styles: HashMap<String, Style>,
    tables: HashMap<String, TableStyle>,
    default_paragraph: Style,
    default_table: TableStyle,
    major_font: Option<FontKind>,
    minor_font: Option<FontKind>,
}

impl RunProps {
    /// These properties with those of `over` on top.
    pub fn with(self, over: RunProps) -> RunProps {
        RunProps {
            size: over.size.or(self.size),
            bold: over.bold.or(self.bold),
            italic: over.italic.or(self.italic),
            underline: over.underline.or(self.underline),
            strike: over.strike.or(self.strike),
            color: over.color.or(self.color),
            highlight: over.highlight.or(self.highlight),
            script: over.script.or(self.script),
            font: over.font.or(self.font),
            caps: over.caps.or(self.caps),
            hidden: over.hidden.or(self.hidden),
        }
    }
}

impl ParaProps {
    pub fn read(node: Node) -> ParaProps {
        let indent = |names: [&str; 2]| {
            let indent = node.child("ind")?;
            let value = names.iter().find_map(|name| indent.number::<f32>(name))?;
            Some(twips(value).clamp(-1000.0, 1000.0))
        };
        let spacing = |name: &str, auto: &str| {
            let spacing = node.child("spacing")?;
            if matches!(spacing.attr(auto), Some("1" | "true" | "on")) {
                return Some(14.0);
            }

            Some(twips(spacing.number(name)?).clamp(0.0, 1000.0))
        };
        let line = node.child("spacing").and_then(|spacing| {
            let value = spacing.number::<f32>("line")?;
            Some(match spacing.attr("lineRule") {
                Some("exact") => (twips(value), LineRule::Exact),
                Some("atLeast") => (twips(value), LineRule::AtLeast),
                _ => (value / 240.0, LineRule::Auto),
            })
        });
        let number = node.child("numPr");

        ParaProps {
            align: node.child_val("jc").map(read_align),
            left: indent(["left", "start"]),
            right: indent(["right", "end"]),
            first: indent(["hanging", "hanging"])
                .map(|hanging| -hanging)
                .or(indent(["firstLine", "firstLine"])),
            before: spacing("before", "beforeAutospacing"),
            after: spacing("after", "afterAutospacing"),
            line,
            shade: node
                .child("shd")
                .map(|shade| shade.attr("fill").and_then(color::parse_hex)),
            contextual: node.flag("contextualSpacing"),
            page_break_before: node.flag("pageBreakBefore"),
            outline: node.child("outlineLvl").and_then(|outline| outline.number("val")),
            number: number.and_then(|number| number.child("numId")?.number("val")),
            level: number.and_then(|number| number.child("ilvl")?.number("val")),
        }
    }

    /// These properties with those of `over` on top.
    pub fn with(self, over: ParaProps) -> ParaProps {
        ParaProps {
            align: over.align.or(self.align),
            left: over.left.or(self.left),
            right: over.right.or(self.right),
            first: over.first.or(self.first),
            before: over.before.or(self.before),
            after: over.after.or(self.after),
            line: over.line.or(self.line),
            shade: over.shade.or(self.shade),
            contextual: over.contextual.or(self.contextual),
            page_break_before: over.page_break_before.or(self.page_break_before),
            outline: over.outline.or(self.outline),
            number: over.number.or(self.number),
            level: over.level.or(self.level),
        }
    }

    pub fn apply(&self, paragraph: &mut Paragraph, font_size: f32) {
        paragraph.align = self.align.unwrap_or_default();
        paragraph.indent_left = self.left.unwrap_or(0.0);
        paragraph.indent_right = self.right.unwrap_or(0.0);
        paragraph.indent_first = self.first.unwrap_or(0.0);
        paragraph.space_before = self.before.unwrap_or(0.0);
        paragraph.space_after = self.after.unwrap_or(0.0);
        paragraph.shade = self.shade.flatten();

        // Common fonts have a line height of about 1.2 times their size.
        let natural = font_size.max(1.0) * 1.2;
        let spacing = match self.line {
            None => 1.0,
            Some((value, LineRule::Auto)) => value,
            Some((points, LineRule::Exact)) => points / natural,
            Some((points, LineRule::AtLeast)) => (points / natural).max(1.0),
        };
        paragraph.line_spacing = if spacing > 0.0 {
            spacing.clamp(0.5, 20.0)
        } else {
            1.0
        };
    }
}

impl TableStyle {
    /// The properties for a cell to which these parts of the style apply.
    pub fn for_cell(&self, conditions: &[&str]) -> TableProps {
        let parts = conditions
            .iter()
            .filter_map(|condition| self.parts.get(*condition));
        parts.fold(self.whole, |props, part| props.with(*part))
    }

    fn with(&self, over: &TableStyle) -> TableStyle {
        let mut parts = self.parts.clone();
        for (name, props) in &over.parts {
            let below = parts.get(name).copied().unwrap_or_default();
            parts.insert(*name, below.with(*props));
        }

        TableStyle {
            borders: self.borders || over.borders,
            whole: self.whole.with(over.whole),
            parts,
        }
    }
}

impl TableProps {
    fn with(self, over: TableProps) -> TableProps {
        TableProps {
            shade: over.shade.or(self.shade),
            run: self.run.with(over.run),
            para: self.para.with(over.para),
        }
    }
}

/// A style as the file has it, without what it inherits.
struct RawStyle<'a> {
    node: Node<'a>,
    based_on: Option<&'a str>,
    own: Style,
    table: Option<TableStyle>,
}

impl StyleSheet {
    pub fn read(tree: Option<&Tree>, theme: &Theme) -> StyleSheet {
        let mut sheet = StyleSheet {
            major_font: Some(font_kind(&theme.major_font)),
            minor_font: Some(font_kind(&theme.minor_font)),
            ..StyleSheet::default()
        };
        let Some(root) = tree.and_then(Tree::root) else {
            return sheet;
        };

        if let Some(defaults) = root.child("docDefaults") {
            let run = defaults.child("rPrDefault").and_then(|node| node.child("rPr"));
            let para = defaults.child("pPrDefault").and_then(|node| node.child("pPr"));
            sheet.run_defaults = run.map(|node| sheet.read_run(node)).unwrap_or_default();
            sheet.para_defaults = para.map(ParaProps::read).unwrap_or_default();
        }

        let mut raw = HashMap::new();
        for node in root.children().filter(|node| node.name() == "style") {
            if let Some(id) = node.attr("styleId") {
                raw.insert(id, sheet.read_style(node));
            }
        }

        for (id, style) in &raw {
            let mut chain = vec![style];
            while let Some(parent) = chain.last().and_then(|style| raw.get(style.based_on?)) {
                if chain.len() >= MAX_CHAIN {
                    break;
                }

                chain.push(parent);
            }

            let is_default = matches!(style.node.attr("default"), Some("1" | "true" | "on"));
            if style.table.is_some() {
                let tables = chain.iter().rev().filter_map(|style| style.table.as_ref());
                let table = tables.fold(TableStyle::default(), |below, table| below.with(table));
                if is_default {
                    sheet.default_table = table.clone();
                }

                sheet.tables.insert(id.to_string(), table);
                continue;
            }

            let merged = chain.iter().rev().fold(Style::default(), |below, style| Style {
                run: below.run.with(style.own.run),
                para: below.para.with(style.own.para),
                heading: if style.own.heading > 0 {
                    style.own.heading
                } else {
                    below.heading
                },
            });
            let heading = merged
                .para
                .outline
                .map_or(merged.heading, heading_of)
                .max(title_level(style.node));
            let merged = Style { heading, ..merged };
            if is_default && style.node.attr("type") == Some("paragraph") {
                sheet.default_paragraph = merged.clone();
            }

            sheet.styles.insert(id.to_string(), merged);
        }

        sheet
    }

    fn read_style<'a>(&self, node: Node<'a>) -> RawStyle<'a> {
        let props = |node: Node| TableProps {
            shade: node
                .child("tcPr")
                .and_then(|cell| cell.child("shd")?.attr("fill"))
                .and_then(color::parse_hex),
            run: node
                .child("rPr")
                .map(|run| self.read_run(run))
                .unwrap_or_default(),
            para: node.child("pPr").map(ParaProps::read).unwrap_or_default(),
        };
        let whole = props(node);
        let table = (node.attr("type") == Some("table")).then(|| TableStyle {
            borders: node
                .child("tblPr")
                .and_then(|table| table.child("tblBorders"))
                .is_some_and(|borders| {
                    borders
                        .children()
                        .any(|edge| !matches!(edge.val(), None | Some("nil" | "none")))
                }),
            whole,
            parts: node
                .children()
                .filter(|node| node.name() == "tblStylePr")
                .filter_map(|node| Some((node.attr("type")?, props(node))))
                .filter_map(|(name, props)| {
                    let known = TABLE_PARTS.iter().find(|part| **part == name)?;
                    Some((*known, props))
                })
                .collect(),
        });
        RawStyle {
            node,
            based_on: node.child_val("basedOn"),
            own: Style {
                run: whole.run,
                para: whole.para,
                heading: title_level(node),
            },
            table,
        }
    }

    pub fn read_run(&self, node: Node) -> RunProps {
        let highlight = node.child_val("highlight").map(color::named);
        let shade = node
            .child("shd")
            .map(|shade| shade.attr("fill").and_then(color::parse_hex));

        RunProps {
            size: node
                .child("sz")
                .and_then(|size| size.number::<f32>("val"))
                .map(|half_points| (half_points / 2.0).clamp(1.0, 1638.0)),
            bold: node.flag("b"),
            italic: node.flag("i"),
            underline: node.flag("u"),
            strike: node.flag("strike").or(node.flag("dstrike")),
            color: node.child_val("color").map(color::parse_hex),
            highlight: highlight.or(shade),
            script: node.child_val("vertAlign").map(|place| match place {
                "superscript" => 1,
                "subscript" => -1,
                _ => 0,
            }),
            font: node.child("rFonts").and_then(|fonts| {
                let theme = fonts.attr("asciiTheme").or_else(|| fonts.attr("hAnsiTheme"));
                match theme {
                    Some(theme) if theme.starts_with("major") => self.major_font,
                    Some(_) => self.minor_font,
                    None => fonts.attr("ascii").or_else(|| fonts.attr("hAnsi")).map(font_kind),
                }
            }),
            caps: node.flag("caps"),
            hidden: node.flag("vanish"),
        }
    }

    pub fn paragraph(&self, id: Option<&str>) -> Style {
        id.and_then(|id| self.styles.get(id))
            .unwrap_or(&self.default_paragraph)
            .clone()
    }

    pub fn character(&self, id: &str) -> RunProps {
        self.styles.get(id).map(|style| style.run).unwrap_or_default()
    }

    pub fn table(&self, id: Option<&str>) -> TableStyle {
        id.and_then(|id| self.tables.get(id))
            .unwrap_or(&self.default_table)
            .clone()
    }
}

/// The heading level that the name of a style tells.
fn title_level(style: Node) -> u8 {
    let name = style.child_val("name").unwrap_or("").to_ascii_lowercase();
    if name == "title" {
        return 1;
    }

    let level = name
        .strip_prefix("heading ")
        .and_then(|level| level.trim().parse::<u8>().ok());
    level
        .filter(|level| (1..=9).contains(level))
        .map_or(0, |level| level.min(6))
}

fn font_kind(name: &str) -> FontKind {
    let name = name.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    let monospace = has(&[
        "mono",
        "courier",
        "consol",
        "menlo",
        "monaco",
        "cascadia",
        "source code",
        "fira code",
        "typewriter",
    ]);
    let serif = !monospace
        && !has(&["sans", "century gothic"])
        && has(&[
            "serif",
            "times",
            "cambria",
            "georgia",
            "garamond",
            "antiqua",
            "palatino",
            "century",
            "constantia",
            "baskerville",
            "didot",
            "bodoni",
            "bookman",
            "caslon",
            "minion",
            "roman",
            "rockwell",
            "charter",
            "sitka",
            "tinos",
            "caladea",
            "merriweather",
            "playfair",
            "song",
            "mincho",
        ]);

    FontKind { monospace, serif }
}

/// The Unicode character for a character of a symbol font. None for a character that has no use.
pub fn symbol(code: u32, font: &str) -> Option<char> {
    let is_private = (0xF000..=0xF0FF).contains(&code);
    let font = font.to_ascii_lowercase();
    let is_wingdings = font.starts_with("wingdings");
    if !is_private && !is_wingdings && font != "symbol" {
        return char::from_u32(code).filter(|char| !char.is_control());
    }

    let code = code & 0xFF;
    // Without a font name, the lists of Word use characters that do not clash.
    if !is_wingdings {
        const GREEK: &str = "αβχδεφγηιϕκλμνοπθρστυϖωξψζ";
        match code {
            0x61..=0x7A => return GREEK.chars().nth(code as usize - 0x61),
            0x57 => return Some('Ω'),
            0x44 => return Some('Δ'),
            0x53 => return Some('Σ'),
            0x2D => return Some('−'),
            0xA3 => return Some('≤'),
            0xB1 => return Some('±'),
            0xB3 => return Some('≥'),
            0xB4 => return Some('×'),
            0xB9 => return Some('≠'),
            0xBB => return Some('≈'),
            0xAE => return Some('→'),
            0xB0 => return Some('°'),
            0xB7 => return Some('•'),
            0x20..=0x7E => return char::from_u32(code),
            _ => {}
        }
    }

    Some(match code {
        0x20 => ' ',
        0x4A => '☺',
        0x6C | 0x9F => '●',
        0x6E => '■',
        0x6F | 0xA8 => '□',
        0x71 | 0x72 => '❑',
        0x75 => '◆',
        0x76 => '❖',
        0x77 => '⬥',
        0xA1 => '○',
        0xA7 => '▪',
        0xD8 => '➢',
        0xE0 => '→',
        0xDF => '←',
        0xF0 => '⇨',
        0xFB => '✗',
        0xFC => '✓',
        0xFD => '☒',
        0xFE => '☑',
        _ => '•',
    })
}
