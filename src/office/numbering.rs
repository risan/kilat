//! Numbers and bullets of lists in .docx files.

use super::docx_styles::{ParaProps, RunProps, StyleSheet, symbol};
use super::xml::{Node, Tree};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

const LEVELS: usize = 9;

type Levels = HashMap<usize, Level>;

#[derive(Clone)]
struct Level {
    start: u32,
    format: String,
    /// Such as `%1.%2.`, or the bullet itself.
    text: String,
    /// A paragraph of a level below this number restarts the count. None means of any level above.
    restarts_after: Option<usize>,
    /// Shows the numbers of all levels as decimals.
    legal: bool,
    para: ParaProps,
    run: RunProps,
}

#[derive(Default)]
struct List {
    template: u32,
    levels: HashMap<usize, Level>,
    starts: HashMap<usize, u32>,
}

#[derive(Default)]
pub struct Numbering {
    /// The abstract lists, which hold the levels and share a counter. Any number of them can be
    /// links to the same levels.
    templates: HashMap<u32, Rc<Levels>>,
    lists: HashMap<u32, List>,
    counters: HashMap<u32, [Option<u32>; LEVELS]>,
    /// Lists whose own start value was used, with the level.
    started: HashSet<(u32, usize)>,
}

pub struct Marker {
    pub text: String,
    pub para: ParaProps,
    pub run: RunProps,
}

impl Numbering {
    pub fn read(tree: Option<&Tree>, styles: &StyleSheet) -> Numbering {
        let mut numbering = Numbering::default();
        let Some(root) = tree.and_then(Tree::root) else {
            return numbering;
        };

        // A list can refer to a style, which refers to the list that has the levels.
        let mut links = Vec::new();
        for node in root.children().filter(|node| node.name() == "abstractNum") {
            let Some(id) = node.number("abstractNumId") else {
                continue;
            };

            if let Some(style) = node.child_val("numStyleLink") {
                links.push((id, style));
            }

            numbering.templates.insert(id, Rc::new(read_levels(node, styles)));
        }

        for node in root.children().filter(|node| node.name() == "num") {
            let template = node.child("abstractNumId").and_then(|node| node.number("val"));
            let Some((id, template)) = node.number("numId").zip(template) else {
                continue;
            };

            let mut list = List {
                template,
                ..List::default()
            };
            for change in node.children().filter(|node| node.name() == "lvlOverride") {
                let start = change.child("startOverride").and_then(|node| node.number("val"));
                if let Some((level, start)) = change.number("ilvl").zip(start) {
                    list.starts.insert(level, start);
                }

                list.levels.extend(read_levels(change, styles));
            }

            numbering.lists.insert(id, list);
        }

        for (id, style) in links {
            let list = styles.paragraph(Some(style)).para.number;
            let template = list
                .and_then(|list| numbering.lists.get(&list))
                .map(|list| list.template);
            if let Some(levels) = template.and_then(|template| numbering.templates.get(&template)) {
                numbering.templates.insert(id, levels.clone());
            }
        }

        numbering
    }

    /// Counts one more paragraph of a list. None when there is no such list.
    pub fn next(&mut self, list_id: u32, level: usize) -> Option<Marker> {
        let list = self.lists.get(&list_id)?;
        let template = self.templates.get(&list.template)?;
        let find = |level: usize| list.levels.get(&level).or_else(|| template.get(&level));
        let settings = find(level)?;

        let counters = self.counters.entry(list.template).or_default();
        let own_start = list
            .starts
            .get(&level)
            .filter(|_| self.started.insert((list_id, level)));
        let count = match (own_start, counters[level]) {
            (Some(start), _) => *start,
            (None, Some(count)) => count.saturating_add(1),
            (None, None) => settings.start,
        };
        counters[level] = Some(count);
        for (deeper, counter) in counters.iter_mut().enumerate().skip(level + 1) {
            let after = find(deeper).and_then(|settings| settings.restarts_after);
            if after.is_none_or(|after| level < after) {
                *counter = None;
            }
        }

        let mut text = String::new();
        let mut chars = settings.text.chars();
        while let Some(char) = chars.next() {
            let place = if char == '%' {
                chars.clone().next().and_then(|digit| digit.to_digit(10))
            } else {
                None
            };
            let Some(shown) = place.and_then(|place| (place as usize).checked_sub(1)) else {
                text.push(char);
                continue;
            };

            chars.next();
            if let Some(shown_settings) = find(shown) {
                let count = counters[shown].unwrap_or(shown_settings.start);
                let format = if settings.legal {
                    "decimal"
                } else {
                    &shown_settings.format
                };
                text.push_str(&format_count(count, format));
            }
        }

        if settings.format == "none" {
            text.clear();
        }

        Some(Marker {
            text,
            para: settings.para,
            run: settings.run,
        })
    }
}

fn read_levels(parent: Node, styles: &StyleSheet) -> Levels {
    let levels = parent
        .children()
        .filter(|node| node.name() == "lvl")
        .filter_map(|node| {
            let run = node.child("rPr");
            let format = node.child_val("numFmt").unwrap_or("decimal").to_string();
            let mut text = node.child_val("lvlText").unwrap_or("").to_string();
            if format == "bullet" {
                let font = run
                    .and_then(|run| run.child("rFonts")?.attr("ascii"))
                    .unwrap_or("");
                text = match text.as_str() {
                    "o" => "◦".to_string(),
                    _ => text
                        .chars()
                        .filter_map(|char| symbol(char as u32, font))
                        .collect(),
                };
            }

            let level = Level {
                start: node
                    .child("start")
                    .and_then(|start| start.number("val"))
                    .unwrap_or(0),
                format,
                // Longer ones are not real, and would be copied into every paragraph.
                text: text.chars().take(200).collect(),
                // The file counts the levels from 1 here, and 0 means never.
                restarts_after: node.child("lvlRestart").and_then(|restart| restart.number("val")),
                legal: node.flag("isLgl").unwrap_or(false),
                para: node.child("pPr").map(ParaProps::read).unwrap_or_default(),
                run: run.map(|run| styles.read_run(run)).unwrap_or_default(),
            };

            let number = node.number("ilvl").filter(|number| *number < LEVELS)?;
            Some((number, level))
        });

    levels.collect()
}

fn format_count(count: u32, format: &str) -> String {
    match format {
        "lowerLetter" => letters(count).to_ascii_lowercase(),
        "upperLetter" => letters(count),
        "lowerRoman" => roman(count).to_ascii_lowercase(),
        "upperRoman" => roman(count),
        "decimalZero" => format!("{count:02}"),
        "ordinal" => {
            let ending = match (count % 10, count % 100) {
                (_, 11..=13) => "th",
                (1, _) => "st",
                (2, _) => "nd",
                (3, _) => "rd",
                _ => "th",
            };
            format!("{count}{ending}")
        }
        "none" | "bullet" => String::new(),
        _ => count.to_string(),
    }
}

/// A to Z, then AA, BB and so on, as Word counts.
fn letters(count: u32) -> String {
    if !(1..=780).contains(&count) {
        return count.to_string();
    }

    let letter = char::from(b'A' + ((count - 1) % 26) as u8);
    std::iter::repeat_n(letter, ((count - 1) / 26 + 1) as usize).collect()
}

fn roman(count: u32) -> String {
    if !(1..=3999).contains(&count) {
        return count.to_string();
    }

    let numerals = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut left = count;
    let mut text = String::new();
    for (value, numeral) in numerals {
        while left >= value {
            text.push_str(numeral);
            left -= value;
        }
    }

    text
}
