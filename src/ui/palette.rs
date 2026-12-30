//! The list in the middle of the window: files, commands, symbols, lines and definitions.

use super::{Cursor, Input, Scroll, Ui};
use crate::app::{Action, COMMANDS, Cmd, FileOp, Focus, ScrollId};
use kilat_core::canvas::Rect;
use kilat_core::definition::{self, DefKind, Location};
use kilat_core::search;
use kilat_core::syntax::Lang;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const LIMIT: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaletteKind {
    Files,
    Commands,
    Symbols,
    Line,
    Definitions,
    Choice,
    /// Asks for the name of a file.
    Name,
}

/// Something to choose: a name, a remark and what it does.
pub struct Choice {
    pub name: String,
    pub detail: String,
    pub action: Action,
}

struct Symbol {
    name: String,
    line: usize,
    column: usize,
    kind: DefKind,
}

pub struct Palette {
    pub kind: PaletteKind,
    pub input: Input,
    pub selected: usize,
    pub scroll: Scroll,
    /// As drawn last, in pixels.
    row_height: i32,
    files: Arc<Vec<String>>,
    symbols: Vec<Symbol>,
    places: Vec<(Location, String)>,
    choices: Vec<Choice>,
    /// What to do with the name, and the file or folder that it is for.
    pub name_for: Option<(FileOp, PathBuf)>,
    hint: String,
    /// What is shown: index into the source list, and the matched letters.
    shown: Vec<(usize, Vec<u32>)>,
}

fn kind_name(kind: DefKind) -> &'static str {
    match kind {
        DefKind::Function => "function",
        DefKind::Method => "method",
        DefKind::Type => "type",
        DefKind::Constant => "constant",
        DefKind::Variable => "variable",
        DefKind::Heading => "heading",
        DefKind::Selector => "selector",
    }
}

impl Palette {
    fn new(kind: PaletteKind) -> Self {
        Self {
            kind,
            input: Input::default(),
            selected: 0,
            scroll: Scroll::default(),
            row_height: 1,
            files: Arc::default(),
            symbols: Vec::new(),
            places: Vec::new(),
            choices: Vec::new(),
            name_for: None,
            hint: String::new(),
            shown: Vec::new(),
        }
    }

    pub fn files(files: Arc<Vec<String>>) -> Self {
        let mut palette = Self::new(PaletteKind::Files);
        palette.set_files(files);

        palette
    }

    pub fn commands() -> Self {
        let mut palette = Self::new(PaletteKind::Commands);
        palette.update();

        palette
    }

    pub fn choices(hint: &str, choices: Vec<Choice>) -> Self {
        let mut palette = Self::new(PaletteKind::Choice);
        palette.hint = hint.to_owned();
        palette.choices = choices;
        palette.update();

        palette
    }

    pub fn name(hint: String, name: &str, op: FileOp, path: PathBuf) -> Self {
        let mut palette = Self::new(PaletteKind::Name);
        palette.hint = hint;
        palette.input.set(name);
        palette.input.select_stem();
        palette.name_for = Some((op, path));

        palette
    }

    pub fn line() -> Self {
        Self::new(PaletteKind::Line)
    }

    pub fn symbols(lang: Lang, text: &str) -> Self {
        let mut palette = Self::new(PaletteKind::Symbols);
        palette.symbols = definition::outline(lang, text)
            .into_iter()
            .map(|def| {
                let start = text[..def.name.start].rfind('\n').map_or(0, |i| i + 1);

                Symbol {
                    name: text[def.name.clone()].to_owned(),
                    line: def.line,
                    column: def.name.start - start,
                    kind: def.kind,
                }
            })
            .collect();
        palette.update();

        palette
    }

    pub fn definitions(places: Vec<Location>, root: Option<&Path>) -> Self {
        let mut palette = Self::new(PaletteKind::Definitions);
        palette.places = places
            .into_iter()
            .map(|place| {
                let path = root
                    .and_then(|r| place.path.strip_prefix(r).ok())
                    .unwrap_or(&place.path);
                let name = format!(
                    "{}:{}",
                    path.display().to_string().replace('\\', "/"),
                    place.line + 1
                );

                (place, name)
            })
            .collect();
        palette.update();

        palette
    }

    pub fn set_files(&mut self, files: Arc<Vec<String>>) {
        self.files = files;
        let selected = self.selected;
        self.update();
        self.selected = selected.min(self.shown.len().saturating_sub(1));
    }

    /// Filters the list after the text changed.
    pub fn update(&mut self) {
        let query = &self.input.text;
        self.shown = match self.kind {
            PaletteKind::Files => search::rank(
                search::split_place(query).0,
                self.files.iter().map(String::as_str),
                LIMIT,
            ),
            PaletteKind::Commands => search::rank(query, COMMANDS.iter().map(|c| c.1), LIMIT),
            PaletteKind::Symbols => search::rank(query, self.symbols.iter().map(|s| s.name.as_str()), 5000),
            PaletteKind::Definitions => search::rank(query, self.places.iter().map(|p| p.1.as_str()), LIMIT),
            PaletteKind::Choice => search::rank(query, self.choices.iter().map(|c| c.name.as_str()), LIMIT),
            PaletteKind::Line | PaletteKind::Name => Vec::new(),
        };
        self.selected = 0;
        self.scroll.jump_to(0.0, 0.0);
    }

    pub fn step(&mut self, by: isize) {
        let count = self.shown.len();

        if count == 0 {
            return;
        }

        self.selected = if by.abs() == 1 {
            (self.selected as isize + by).rem_euclid(count as isize) as usize
        } else {
            (self.selected as isize + by).clamp(0, count as isize - 1) as usize
        };
        let height = self.row_height as f64;
        self.scroll.reveal_y(
            self.selected as f64 * height,
            (self.selected + 1) as f64 * height,
            0.0,
        );
    }

    fn visible_rows(&self) -> usize {
        self.shown.len().clamp(1, 12)
    }

    fn source(&self, index: usize) -> Option<usize> {
        self.shown.get(index).map(|s| s.0)
    }

    pub fn file(&self, index: usize) -> Option<String> {
        self.files.get(self.source(index)?).cloned()
    }

    pub fn command(&self, index: usize) -> Option<Cmd> {
        COMMANDS.get(self.source(index)?).map(|c| c.0)
    }

    pub fn choice(&self, index: usize) -> Option<Action> {
        self.choices.get(self.source(index)?).map(|c| c.action.clone())
    }

    pub fn place(&self, index: usize) -> Option<Location> {
        self.places.get(self.source(index)?).map(|p| p.0.clone())
    }

    pub fn symbol(&self, index: usize) -> Option<(usize, usize)> {
        self.symbols.get(self.source(index)?).map(|s| (s.line, s.column))
    }

    pub fn draw(&mut self, ui: &mut Ui, area: Rect) {
        let theme = ui.theme;
        let row = ui.px(if self.kind == PaletteKind::Definitions {
            44.0
        } else {
            30.0
        });
        self.row_height = row;
        let field = ui.px(42.0);
        let width = ui.px(620.0).min(area.w - ui.px(24.0));
        let rows = if self.shown.is_empty() {
            0
        } else {
            self.visible_rows() as i32
        };
        let most = (area.h - ui.px(120.0) - field).max(row);
        let list_height = (rows * row).min(most);
        let foot = if rows > 0 { ui.px(12.0) } else { 0 };
        let rect = Rect::new(
            area.x + (area.w - width) / 2,
            area.y + ui.px(56.0),
            width,
            field + list_height + foot,
        );
        ui.popup(rect);
        ui.hits.push(super::Hit {
            rect,
            action: Action::Nothing,
            cursor: Cursor::Arrow,
        });
        let mut inner = rect;
        let mut top = inner.cut_top(field);
        top.cut_left(ui.px(16.0));
        top.cut_right(ui.px(16.0));
        let hint = match self.kind {
            PaletteKind::Files => "Go to file, or file:line",
            PaletteKind::Commands => "Type a command",
            PaletteKind::Symbols => "Go to symbol",
            PaletteKind::Line => "Go to line, or line:column",
            PaletteKind::Definitions => "Several definitions found",
            PaletteKind::Choice | PaletteKind::Name => &self.hint,
        };

        // A field with a name in it says nothing about its purpose.
        if self.kind == PaletteKind::Name {
            let font = ui.small_font();
            let width = ui.text.width(font, hint).ceil() as i32 + 1;
            let right = top.cut_right(width.min(top.w / 2));
            top.cut_right(ui.px(10.0));
            ui.label(font, right, hint, theme.muted);
        }

        let hint = if self.kind == PaletteKind::Name {
            "Name"
        } else {
            hint
        };
        self.input.draw(ui, top, hint, true);
        ui.hit(top, Action::Focus(Focus::View), Cursor::Text);

        if rows == 0 {
            return;
        }

        ui.canvas
            .fill(Rect::new(rect.x + 1, inner.y, rect.w - 2, 1), theme.border);
        inner.cut_top(ui.px(6.0));
        let list = Rect::new(rect.x + ui.px(6.0), inner.y, rect.w - ui.px(12.0), list_height);
        self.scroll
            .set_size(list, 0.0, (self.shown.len() as i32 * row) as f64);
        ui.animating |= self.scroll.tick(ui.now);
        let old = ui.canvas.push_clip(list);
        let first = (self.scroll.y / row as f64) as usize;

        for index in first..self.shown.len().min(first + rows as usize + 2) {
            let y = list.y + (index as f64 * row as f64 - self.scroll.y).round() as i32;
            let place = Rect::new(list.x, y, list.w, row);
            let hovered = ui.hit(place.intersect(list), Action::PaletteRow(index), Cursor::Arrow);

            if index == self.selected || hovered {
                let color = if index == self.selected {
                    theme.active
                } else {
                    theme.hover
                };
                ui.canvas.fill_round(place, 5.0 * ui.scale, color);
            }

            self.draw_row(ui, index, place);
        }

        ui.canvas.set_clip(old);
        self.scroll
            .draw_bars(ui, |v| Action::Scrollbar(ScrollId::Palette, v));
    }

    fn draw_row(&self, ui: &mut Ui, index: usize, rect: Rect) {
        let theme = ui.theme;
        let (font, small) = (ui.font(), ui.small_font());
        let (source, marks) = &self.shown[index];
        let mut inner = rect;
        inner.cut_left(ui.px(10.0));
        inner.cut_right(ui.px(10.0));

        match self.kind {
            PaletteKind::Files => {
                let file = &self.files[*source];
                let at = file.rfind('/').map_or(0, |i| i + 1);
                let in_name: Vec<u32> = marks
                    .iter()
                    .filter(|m| **m >= at as u32)
                    .map(|m| m - at as u32)
                    .collect();
                let x = ui.label_marked(font, inner, &file[at..], &in_name, theme.text);
                inner.cut_left(x as i32 - inner.x + ui.px(10.0));
                ui.label_marked(small, inner, file[..at].trim_end_matches('/'), marks, theme.muted);
            }
            PaletteKind::Commands => {
                let (_, name, keys) = COMMANDS[*source];
                let width = ui.text.width(small, keys).ceil() as i32;
                let right = inner.cut_right(width + 1);
                ui.label(small, right, keys, theme.muted);
                ui.label_marked(font, inner, name, marks, theme.text);
            }
            PaletteKind::Symbols => {
                let symbol = &self.symbols[*source];
                let detail = format!("{}  :{}", kind_name(symbol.kind), symbol.line + 1);
                let width = ui.text.width(small, &detail).ceil() as i32;
                let right = inner.cut_right(width + 1);
                ui.label(small, right, &detail, theme.muted);
                ui.label_marked(font, inner, &symbol.name, marks, theme.text);
            }
            PaletteKind::Definitions => {
                let (place, name) = &self.places[*source];
                let code = ui
                    .text
                    .font(crate::text::Family::Mono, 12.0 * ui.scale, false, false);
                inner.cut_top(ui.px(3.0));
                let top = inner.cut_top(ui.px(20.0));
                ui.label(code, top, &place.preview, theme.text);
                let bottom = inner.cut_top(ui.px(18.0));
                ui.label_marked(small, bottom, name, marks, theme.muted);
            }
            PaletteKind::Choice => {
                let choice = &self.choices[*source];
                let width = ui.text.width(small, &choice.detail).ceil() as i32 + 1;
                let right = inner.cut_right(width.min(inner.w * 2 / 3));
                ui.label(small, right, &choice.detail, theme.muted);
                ui.label_marked(font, inner, &choice.name, marks, theme.text);
            }
            PaletteKind::Line | PaletteKind::Name => {}
        }
    }
}
