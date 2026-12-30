//! Everything around the active view: title bar with tabs, status bar, find bar, dialogs.

use super::{Cursor, Input, Ui};
use crate::app::{Action, App, Cmd, Focus, ModalAction, Tab, View};
use crate::text::Family;
use crate::ui::editor::MAX_FOUND;
use kilat_core::canvas::{Rect, with_alpha};
use kilat_core::search::{Query, SearchOption};
use regex::Regex;
use std::path::PathBuf;

const ICON_MENU: char = '\u{E700}';
pub const ICON_CLOSE: char = '\u{E8BB}';
const ICON_MINIMIZE: char = '\u{E921}';
const ICON_MAXIMIZE: char = '\u{E922}';
const ICON_RESTORE: char = '\u{E923}';
const ICON_SIDEBAR: char = '\u{E90D}';
const ICON_UP: char = '\u{E70E}';
const ICON_DOWN: char = '\u{E70D}';
const ICON_CLOSED: char = '\u{E76C}';

impl App {
    pub fn draw_title(&mut self, area: Rect) {
        let ui = &mut self.ui;
        let theme = ui.theme;
        ui.canvas.fill(area, theme.title);
        let mut rest = area;

        // Window buttons
        let width = ui.px(46.0);
        let glyph = if self.maximized {
            ICON_RESTORE
        } else {
            ICON_MAXIMIZE
        };

        for (icon, action) in [
            (ICON_CLOSE, Action::Close),
            (glyph, Action::Maximize),
            (ICON_MINIMIZE, Action::Minimize),
        ] {
            let rect = rest.cut_right(width);
            let close = action == Action::Close;
            let hovered = ui.hit(rect, action, Cursor::Arrow);

            if hovered {
                ui.canvas.fill(rect, if close { 0xFFC42B1C } else { theme.hover });
            }

            let color = if hovered && close { 0xFFFFFFFF } else { theme.muted };
            ui.icon(rect, icon, 10.0, color);
        }

        // Menu, side bar and folder name
        let side = if self.settings.sidebar {
            ui.px(self.sidebar.width)
        } else {
            ui.px(84.0)
        };
        let mut left = rest.cut_left(side);
        left.cut_left(ui.px(6.0));
        let size = ui.px(28.0);
        let top = area.y + (area.h - size) / 2;

        for (icon, cmd, tip) in [
            (ICON_MENU, Cmd::Commands, "All commands (Ctrl+Shift+P)"),
            (ICON_SIDEBAR, Cmd::ToggleSidebar, "Side bar (Ctrl+B)"),
        ] {
            let x = left.cut_left(size + ui.px(4.0)).x;
            ui.icon_button(Rect::new(x, top, size, size), icon, false, Action::Cmd(cmd), tip);
        }

        if self.settings.sidebar {
            let name = self.root.as_deref().map(crate::app::file_title);
            let mut place = left;
            place.cut_left(ui.px(6.0));
            place.cut_right(ui.px(8.0));

            let cmd = if self.settings.recent.len() > 1 {
                Cmd::OpenRecent
            } else {
                Cmd::OpenFolder
            };

            if ui.hit(place, Action::Cmd(cmd), Cursor::Hand) {
                if let Some(root) = &self.root {
                    ui.tip = Some((place, root.display().to_string()));
                }

                let back = Rect::new(place.x - ui.px(6.0), top, place.w + ui.px(6.0), size);
                ui.canvas.fill_round(back, 5.0 * ui.scale, theme.hover);
            }

            let font = ui.bold_font();
            ui.label(font, place, name.as_deref().unwrap_or("Open folder"), theme.text);
        }

        self.draw_tabs(rest);
        let line = Rect::new(area.x, area.bottom() - 1, area.w, 1);
        // The active tab is open to the view below it.
        let active = self
            .ui
            .hits
            .iter()
            .find(|h| h.action == Action::SelectTab(self.active))
            .map(|h| h.rect);
        let border = self.ui.theme.border;

        match active {
            Some(tab) => {
                self.ui
                    .canvas
                    .fill(Rect::new(line.x, line.y, tab.x - line.x, 1), border);
                self.ui.canvas.fill(
                    Rect::new(tab.right(), line.y, line.right() - tab.right(), 1),
                    border,
                );
            }
            None => self.ui.canvas.fill(line, border),
        }
    }

    fn draw_tabs(&mut self, area: Rect) {
        if self.tabs.is_empty() {
            return;
        }

        let ui = &mut self.ui;
        let theme = ui.theme;
        let font = ui.font();
        let mut area = area;
        // Some free space stays, to move the window.
        area.cut_right(ui.px(60.0));
        let close = ui.px(20.0);
        let small = ui.small_font();
        let folders: Vec<Option<String>> = (0..self.tabs.len())
            .map(|i| folder_of_twin(&self.tabs, i))
            .collect();
        let widths: Vec<i32> = self
            .tabs
            .iter()
            .zip(&folders)
            .map(|(tab, folder)| {
                let folder = folder
                    .as_ref()
                    .map_or(0.0, |f| ui.text.width(small, f) + 6.0 * ui.scale);
                let width = (ui.text.width(font, &tab.title) + folder) as i32;

                (width + ui.px(48.0)).clamp(ui.px(90.0), ui.px(240.0))
            })
            .collect();
        let total: i32 = widths.iter().sum();
        let before: i32 = widths[..self.active].iter().sum();

        if self.sidebar.reveal_tab {
            self.sidebar.reveal_tab = false;
            self.tab_scroll = self
                .tab_scroll
                .min(before)
                .max(before + widths[self.active] - area.w);
        }

        self.tab_scroll = self.tab_scroll.clamp(0, (total - area.w).max(0));
        let old = ui.canvas.push_clip(area);
        let mut x = area.x - self.tab_scroll;

        for (i, tab) in self.tabs.iter().enumerate() {
            let full = Rect::new(x, area.y, widths[i], area.h);
            x += widths[i];
            let rect = full.intersect(area);

            if rect.is_empty() {
                continue;
            }

            let active = i == self.active;
            let hovered = ui.hit(rect, Action::SelectTab(i), Cursor::Arrow);

            if active {
                ui.canvas.fill(full, theme.editor);
                ui.canvas
                    .fill(Rect::new(full.x, full.y, full.w, ui.px(2.0)), theme.accent);
            } else if hovered {
                ui.canvas.fill(full, theme.hover);
            }

            ui.canvas
                .fill(Rect::new(full.right() - 1, full.y, 1, full.h), theme.border);
            let mut inner = full;
            inner.cut_left(ui.px(14.0));
            let mut button = inner.cut_right(ui.px(28.0));
            button = Rect::new(
                button.x + (button.w - close) / 2,
                button.y + (button.h - close) / 2,
                close,
                close,
            );
            let color = if active { theme.text } else { theme.muted };
            let end = ui.label(font, inner, &tab.title, color);

            if let Some(folder) = &folders[i] {
                inner.cut_left(end as i32 - inner.x + ui.px(6.0));
                ui.label(small, inner, folder, theme.muted);
            }

            if hovered && let Some(path) = &tab.path {
                ui.tip = Some((rect, path.display().to_string()));
            }

            if ui.is_over(rect) || (active && !tab.is_dirty()) {
                let visible = button.intersect(area);

                if ui.hit(visible, Action::CloseTab(i), Cursor::Arrow) {
                    ui.canvas.fill_round(button, 4.0 * ui.scale, theme.active);
                }

                ui.icon(button, ICON_CLOSE, 8.5, theme.muted);
            } else if tab.is_dirty() {
                let center = (
                    button.x as f32 + close as f32 / 2.0,
                    button.y as f32 + close as f32 / 2.0,
                );
                ui.canvas.circle(center, 4.0 * ui.scale, theme.accent);
            }
        }

        ui.canvas.set_clip(old);
    }

    pub fn draw_status(&mut self, area: Rect) {
        let ui = &mut self.ui;
        let theme = ui.theme;
        ui.canvas.fill(area, theme.panel);
        ui.canvas.fill(Rect::new(area.x, area.y, area.w, 1), theme.border);
        let font = ui.small_font();
        let mut left = area;
        left.cut_left(ui.px(12.0));

        if let Some(status) = &self.status {
            let count = status.changes.len();
            let text = match count {
                0 => status.branch.clone(),
                1 => format!("{}   1 change", status.branch),
                _ => format!("{}   {count} changes", status.branch),
            };
            draw_branch(ui, left.cut_left(ui.px(16.0)));
            let width = ui.text.width(font, &text).ceil() as i32;
            let rect = left.cut_left(width + ui.px(8.0));
            let hovered = ui.hit(rect, Action::Cmd(Cmd::ShowChanges), Cursor::Hand);
            ui.label(font, rect, &text, if hovered { theme.text } else { theme.muted });
        }

        let mut parts: Vec<(String, Option<Cmd>)> = Vec::new();

        match self.tabs.get(self.active).map(|t| &t.view) {
            Some(View::Editor(editor)) => {
                let buffer = &editor.buffer;
                let head = buffer.primary().head;
                let line = buffer.line_of(head);
                let start = buffer.line_start(line);
                let column = if head - start < 5000 {
                    buffer.slice(start..head).chars().count()
                } else {
                    head - start
                };
                parts.push((editor.lang().name().to_owned(), Some(Cmd::ChangeLanguage)));
                let eol = if buffer.eol == "\n" { "LF" } else { "CRLF" };
                parts.push((eol.to_owned(), Some(Cmd::ChangeEol)));
                let bom = if buffer.bom { " BOM" } else { "" };
                parts.push((
                    format!("{}{bom}", buffer.encoding.name()),
                    Some(Cmd::ChangeEncoding),
                ));
                let indent = &buffer.indent;
                parts.push((
                    if indent == "\t" {
                        "Tabs".into()
                    } else {
                        format!("Spaces: {}", indent.len())
                    },
                    Some(Cmd::ChangeIndent),
                ));

                if buffer.sels().len() > 1 {
                    parts.push((format!("{} carets", buffer.sels().len()), None));
                } else if !buffer.primary().is_empty() {
                    parts.push((format!("{} selected", buffer.primary().range().len()), None));
                }

                parts.push((
                    format!("Ln {}, Col {}", line + 1, column + 1),
                    Some(Cmd::GoToLine),
                ));
            }
            Some(View::Grid(grid)) => parts = grid.status().into_iter().map(|s| (s, None)).collect(),
            Some(View::Doc(doc)) => parts.push((doc.status(), None)),
            Some(View::Diff(diff)) => parts.push((diff.status(), None)),
            _ => {}
        }

        let mut right = area;
        right.cut_right(ui.px(12.0));

        if crate::update::is_newer(&self.settings.update_found) {
            let text = if self.restart.is_some() {
                "Restart to update".to_owned()
            } else {
                format!("Update to {}", self.settings.update_found)
            };
            let width = ui.text.width(font, &text).ceil() as i32 + ui.px(16.0);
            let rect = right.cut_right(width);
            right.cut_right(ui.px(14.0));
            let button = Rect::new(rect.x, rect.y + ui.px(4.0), rect.w, rect.h - ui.px(7.0));
            ui.hit(rect, Action::Cmd(Cmd::Update), Cursor::Hand);
            ui.canvas.fill_round(button, 4.0 * ui.scale, theme.accent);
            ui.label_centered(font, button, &text, theme.on_accent);
        }

        for (text, cmd) in parts {
            let width = ui.text.width(font, &text).ceil() as i32;
            let rect = right.cut_right(width + 1);
            right.cut_right(ui.px(18.0));
            let hovered = cmd.is_some_and(|cmd| ui.hit(rect, Action::Cmd(cmd), Cursor::Hand));
            ui.label(font, rect, &text, if hovered { theme.text } else { theme.muted });
        }
    }

    /// Says what the thing under the mouse is, below it or above it.
    pub fn draw_tip(&mut self, area: Rect) {
        let ui = &mut self.ui;
        let Some((place, text)) = ui.tip.take() else {
            return;
        };

        let font = ui.small_font();
        let width = (ui.text.width(font, &text).ceil() as i32 + ui.px(18.0)).min(area.w);
        let (height, gap) = (ui.px(26.0), ui.px(5.0));
        let x = place.x.min(area.right() - width - gap).max(area.x);
        let below = place.bottom() + gap;
        let y = if below + height > area.bottom() {
            place.y - gap - height
        } else {
            below
        };
        let rect = Rect::new(x, y, width, height);
        ui.popup(rect);
        let color = ui.theme.text;
        ui.label_centered(font, rect.inset(ui.px(6.0)), &text, color);
    }

    pub fn draw_toast(&mut self, area: Rect) {
        let Some((text, _)) = &self.toast else {
            return;
        };

        let ui = &mut self.ui;
        let font = ui.font();
        let width = (ui.text.width(font, text).ceil() as i32 + ui.px(32.0)).min(area.w - ui.px(20.0));
        let rect = Rect::new(
            area.x + (area.w - width) / 2,
            area.bottom() - ui.px(58.0),
            width,
            ui.px(36.0),
        );
        ui.popup(rect);
        let color = ui.theme.text;
        ui.label_centered(font, rect.inset(ui.px(8.0)), text, color);
    }
}

fn draw_branch(ui: &mut Ui, rect: Rect) {
    let s = ui.scale;
    let (x, y) = (rect.x as f32 + 4.0 * s, rect.y as f32 + rect.h as f32 / 2.0);
    let color = ui.theme.muted;
    let width = 1.3 * s;
    ui.canvas
        .polyline(&[(x, y - 3.0 * s), (x, y + 3.0 * s)], width, color);
    ui.canvas.polyline(
        &[(x + 6.0 * s, y - 2.5 * s), (x + 5.4 * s, y), (x, y + 1.6 * s)],
        width,
        color,
    );

    for (cx, cy) in [(x, y - 4.2 * s), (x, y + 4.2 * s), (x + 6.0 * s, y - 4.2 * s)] {
        ui.canvas.circle((cx, cy), 1.9 * s, color);
    }
}

/// The folder of a tab, when another tab has the same name.
fn folder_of_twin(tabs: &[Tab], index: usize) -> Option<String> {
    let tab = &tabs[index];
    let twin = |t: &Tab| t.id != tab.id && t.title == tab.title && t.path != tab.path;

    if !tabs.iter().any(twin) {
        return None;
    }

    Some(crate::app::file_title(tab.path.as_ref()?.parent()?))
}

pub fn draw_welcome(ui: &mut Ui, area: Rect, recent: &[PathBuf]) {
    let theme = ui.theme;
    let title = ui.text.font(Family::Ui, 30.0 * ui.scale, true, false);
    let font = ui.font();
    let row = ui.px(30.0);
    let rows = [
        (Cmd::OpenFolder, "Open folder", "Ctrl+K"),
        (Cmd::OpenFile, "Open file", "Ctrl+O"),
        (Cmd::QuickOpen, "Go to file", "Ctrl+P"),
        (Cmd::ProjectSearch, "Search in project", "Ctrl+Shift+F"),
        (Cmd::Commands, "All commands", "Ctrl+Shift+P"),
    ];
    let width = ui.px(300.0).min(area.w);
    let recent = &recent[..recent.len().min(5)];
    let more = if recent.is_empty() {
        0
    } else {
        ui.px(44.0) + row * recent.len() as i32
    };
    let height = ui.px(64.0) + row * rows.len() as i32 + more;
    let mut place = Rect::new(
        area.x + (area.w - width) / 2,
        area.y + (area.h - height) / 2,
        width,
        height,
    );
    let heading = place.cut_top(ui.px(64.0));
    ui.label_centered(title, heading, "Kilat", theme.faint);

    for (cmd, name, keys) in rows {
        let rect = place.cut_top(row);

        if ui.hit(rect, Action::Cmd(cmd), Cursor::Hand) {
            ui.canvas.fill_round(rect, 5.0 * ui.scale, theme.hover);
        }

        let mut inner = rect;
        inner.cut_left(ui.px(12.0));
        inner.cut_right(ui.px(12.0));
        let keys_width = ui.text.width(font, keys).ceil() as i32;
        let right = inner.cut_right(keys_width + 1);
        ui.label(font, inner, name, theme.text);
        ui.label(font, right, keys, theme.muted);
    }

    if recent.is_empty() {
        return;
    }

    let small = ui.small_font();
    let mut heading = place.cut_top(ui.px(44.0));
    heading.cut_top(ui.px(16.0));
    heading.cut_left(ui.px(12.0));
    ui.label(small, heading, "Recent folders", theme.muted);

    for folder in recent {
        let rect = place.cut_top(row);

        if ui.hit(rect, Action::OpenFolder(folder.clone()), Cursor::Hand) {
            ui.canvas.fill_round(rect, 5.0 * ui.scale, theme.hover);
        }

        let mut inner = rect;
        inner.cut_left(ui.px(12.0));
        inner.cut_right(ui.px(12.0));
        let end = ui.label(font, inner, &crate::app::file_title(folder), theme.text);
        inner.cut_left(end as i32 - inner.x + ui.px(10.0));
        let parent = folder.parent().map(|p| p.display().to_string());
        ui.label(small, inner, &parent.unwrap_or_default(), theme.muted);
    }
}

pub struct Modal {
    pub title: String,
    pub text: String,
    /// Escape is the one that cancels, or the last one.
    pub buttons: Vec<(&'static str, ModalAction)>,
    /// The button that Return presses.
    pub default: usize,
}

impl Modal {
    pub fn draw(&self, ui: &mut Ui, area: Rect) {
        let theme = ui.theme;
        let shade = with_alpha(theme.shadow, if theme.dark { 110 } else { 60 });
        ui.canvas.fill(area, shade);
        let (font, bold) = (ui.font(), ui.bold_font());
        let width = ui.px(440.0).min(area.w - ui.px(20.0));
        let pad = ui.px(20.0);
        let line = ui.px(20.0);
        let lines = wrap(ui, font, &self.text, (width - 2 * pad) as f32);
        let height = ui.px(108.0) + line * lines.len() as i32;
        let rect = Rect::new(
            area.x + (area.w - width) / 2,
            area.y + (area.h - height) / 3,
            width,
            height,
        );
        ui.popup(rect);
        let mut inner = rect.inset(pad);
        let title = inner.cut_top(ui.px(26.0));
        ui.label(bold, title, &self.title, theme.text);

        for text in &lines {
            let row = inner.cut_top(line);
            ui.label(font, row, text, theme.muted);
        }

        let mut buttons = inner.cut_bottom(ui.px(30.0));

        for (i, (name, _)) in self.buttons.iter().enumerate() {
            let width = ui.text.width(font, name).ceil() as i32 + ui.px(28.0);
            let button = buttons.cut_left(width);
            buttons.cut_left(ui.px(8.0));
            ui.text_button(button, name, i == self.default, Action::ModalButton(i));
        }
    }
}

/// Breaks text into lines that fit the width.
pub fn wrap(ui: &mut Ui, font: crate::text::Font, text: &str, width: f32) -> Vec<String> {
    let mut lines = Vec::new();

    for paragraph in text.lines() {
        let mut line = String::new();

        for word in paragraph.split_inclusive([' ', '\\', '/']) {
            if !line.is_empty() && ui.text.width(font, &line) + ui.text.width(font, word.trim_end()) > width {
                lines.push(std::mem::take(&mut line));
            }

            line.push_str(word);
        }

        lines.push(line);
    }

    lines
}

#[derive(Default)]
pub struct FindBar {
    pub query: Input,
    pub replace: Input,
    pub show_replace: bool,
    pub query_options: Query,
    pub pattern: Option<Regex>,
    error: bool,
}

impl FindBar {
    pub fn compile(&mut self) {
        self.pattern = None;
        self.error = false;

        if self.query.text.is_empty() {
            return;
        }

        self.query_options.text = self.query.text.clone();

        match self.query_options.compile_for_text() {
            Ok(pattern) => self.pattern = Some(pattern),
            Err(_) => self.error = true,
        }
    }

    pub fn draw(&mut self, app: &mut App, area: Rect) {
        let focus = app.focus;
        let in_selection = match app.tab().map(|t| &t.view) {
            Some(View::Editor(editor)) => Some(editor.buffer.scope.is_some()),
            _ => None,
        };
        let is_editor = in_selection.is_some();
        let count = match app.tabs.get(app.active).map(|t| &t.view) {
            _ if self.error => "Bad pattern".to_owned(),
            Some(View::Editor(e)) if self.pattern.is_some() => match (e.found.len(), e.found_index()) {
                (0, _) => "No results".to_owned(),
                (MAX_FOUND, _) => format!("{MAX_FOUND} or more"),
                (n, Some(i)) => format!("{i} of {n}"),
                (n, None) => format!("{n} found"),
            },
            _ => String::new(),
        };
        let ui = &mut app.ui;
        let theme = ui.theme;
        let row = ui.px(28.0);
        let gap = ui.px(8.0);
        let replace = self.show_replace && is_editor;
        let width = ui.px(500.0).min(area.w - 2 * gap);
        let height = if replace { 2 * row + 3 * gap } else { row + 2 * gap };
        let rect = Rect::new(area.right() - width - ui.px(20.0), area.y + gap, width, height);
        ui.popup(rect);
        ui.hits.push(super::Hit {
            rect,
            action: Action::Nothing,
            cursor: Cursor::Arrow,
        });
        let mut inner = rect.inset(gap);
        let mut line = inner.cut_top(row);

        for (icon, action, tip) in [
            (ICON_CLOSE, Action::CloseFind, "Close (Esc)"),
            (ICON_DOWN, Action::Cmd(Cmd::FindNext), "Next (F3)"),
            (ICON_UP, Action::Cmd(Cmd::FindPrevious), "Previous (Shift+F3)"),
        ] {
            let button = line.cut_right(row);
            ui.icon_button(button, icon, false, action, tip);
        }

        let font = ui.small_font();
        let place = line.cut_right(ui.px(78.0));
        ui.label_centered(
            font,
            place,
            &count,
            if self.error { theme.deleted } else { theme.muted },
        );

        if let Some(on) = in_selection {
            let button = line.cut_right(ui.px(30.0));
            let tip = "Only in the selection (Alt+L)";
            toggle_button(ui, button, "Sel", on, Action::FindInSelection, tip);
        }

        option_buttons(ui, &mut line, &self.query_options, Action::FindOption);

        if is_editor {
            let button = line.cut_left(ui.px(22.0));
            replace_button(ui, button, replace, Action::ToggleReplace);
        }

        line.cut_right(ui.px(4.0));
        let field = self.query.draw_boxed(ui, line, "Find", focus == Focus::Find);
        ui.hit(field, Action::Focus(Focus::Find), Cursor::Text);

        if replace {
            inner.cut_top(gap);
            let mut line = inner.cut_top(row);
            line.cut_left(ui.px(22.0));
            let all = line.cut_right(ui.px(44.0));
            ui.text_button(all, "All", false, Action::ReplaceAll);
            line.cut_right(ui.px(4.0));
            let one = line.cut_right(ui.px(74.0));
            ui.text_button(one, "Replace", false, Action::ReplaceOne);
            line.cut_right(ui.px(6.0));
            let field = self
                .replace
                .draw_boxed(ui, line, "Replace with", focus == Focus::Replace);
            ui.hit(field, Action::Focus(Focus::Replace), Cursor::Text);
        }
    }
}

/// The switches for upper and lower case, whole words and regular expressions, from the right.
pub fn option_buttons(ui: &mut Ui, line: &mut Rect, query: &Query, action: fn(SearchOption) -> Action) {
    for (name, on, option, tip) in [
        (
            ".*",
            query.regex,
            SearchOption::Regex,
            "Regular expression (Alt+R)",
        ),
        ("W", query.word, SearchOption::Word, "Whole words (Alt+W)"),
        ("Aa", query.case, SearchOption::Case, "Match case (Alt+C)"),
    ] {
        let button = line.cut_right(ui.px(25.0));
        toggle_button(ui, button, name, on, action(option), tip);
    }
}

/// The arrow that shows or hides the field for the new text.
pub fn replace_button(ui: &mut Ui, rect: Rect, open: bool, action: Action) {
    let icon = if open { ICON_DOWN } else { ICON_CLOSED };
    let hovered = ui.hit(rect, action, Cursor::Hand);

    if hovered {
        ui.tip = Some((rect, "Replace".to_owned()));
    }

    let color = if hovered { ui.theme.text } else { ui.theme.muted };
    ui.icon(rect, icon, 8.0, color);
}

fn toggle_button(ui: &mut Ui, rect: Rect, name: &str, on: bool, action: Action, tip: &str) {
    let theme = ui.theme;
    let hovered = ui.hit(rect, action, Cursor::Hand);

    if hovered {
        ui.tip = Some((rect, tip.to_owned()));
    }

    if on || hovered {
        let color = if on {
            with_alpha(theme.accent, 60)
        } else {
            theme.hover
        };
        ui.canvas
            .fill_round(rect.inset(ui.px(1.0)), 4.0 * ui.scale, color);
    }

    let font = ui.small_font();
    ui.label_centered(font, rect, name, if on { theme.accent } else { theme.muted });
}
