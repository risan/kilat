//! The menu that a right click opens.

use super::{Cursor, Hit, Ui};
use crate::app::{Action, COMMANDS, Cmd};
use kilat_core::canvas::Rect;

pub struct MenuItem {
    name: &'static str,
    keys: &'static str,
    pub action: Action,
}

impl MenuItem {
    pub fn new(name: &'static str, action: Action) -> Self {
        Self {
            name,
            keys: "",
            action,
        }
    }

    pub fn with_keys(self, keys: &'static str) -> Self {
        Self { keys, ..self }
    }

    /// With the name and the keys from the list of commands.
    pub fn cmd(cmd: Cmd) -> Self {
        let known = COMMANDS.iter().find(|c| c.0 == cmd);
        let (name, keys) = known.map_or(("", ""), |c| (c.1, c.2));

        Self {
            name,
            keys,
            action: Action::Cmd(cmd),
        }
    }
}

pub struct Menu {
    /// Where the mouse was.
    pub at: (i32, i32),
    /// Groups with a line between them.
    pub groups: Vec<Vec<MenuItem>>,
    pub selected: Option<usize>,
}

impl Menu {
    pub fn step(&mut self, by: isize) {
        let count: usize = self.groups.iter().map(Vec::len).sum();
        let from = self.selected.map_or(if by > 0 { -1 } else { 0 }, |s| s as isize);
        self.selected = Some((from + by).rem_euclid(count as isize) as usize);
    }

    pub fn action(&self, index: usize) -> Option<Action> {
        let item = self.groups.iter().flatten().nth(index)?;

        Some(item.action.clone())
    }

    #[cfg(feature = "script")]
    pub fn find(&self, name: &str) -> Option<usize> {
        self.groups.iter().flatten().position(|item| item.name == name)
    }

    pub fn draw(&self, ui: &mut Ui, area: Rect) {
        let theme = ui.theme;
        let (font, small) = (ui.font(), ui.small_font());
        let (row, pad, gap) = (ui.px(26.0), ui.px(5.0), ui.px(9.0));
        let items = || self.groups.iter().flatten();
        let widest = items()
            .map(|item| ui.text.width(font, item.name) + ui.text.width(small, item.keys))
            .fold(0.0, f32::max);
        let width = widest.ceil() as i32 + ui.px(64.0);
        let height = items().count() as i32 * row + (self.groups.len() as i32 - 1) * gap + 2 * pad;
        let x = self.at.0.min(area.right() - width - pad).max(area.x);
        let y = self.at.1.min(area.bottom() - height - pad).max(area.y);
        let rect = Rect::new(x, y, width, height);
        ui.popup(rect);
        ui.hits.push(Hit {
            rect,
            action: Action::Nothing,
            cursor: Cursor::Arrow,
        });
        let mut inner = rect.inset(pad);
        let mut index = 0;

        for (i, group) in self.groups.iter().enumerate() {
            if i > 0 {
                let line = inner.cut_top(gap);
                let line = Rect::new(line.x, line.y + gap / 2, line.w, 1);
                ui.canvas.fill(line, theme.border);
            }

            for item in group {
                let mut place = inner.cut_top(row);

                if ui.hit(place, Action::MenuRow(index), Cursor::Arrow) || self.selected == Some(index) {
                    ui.canvas.fill_round(place, 5.0 * ui.scale, theme.active);
                }

                place.cut_left(ui.px(12.0));
                place.cut_right(ui.px(12.0));
                let keys = ui.text.width(small, item.keys).ceil() as i32 + 1;
                let keys_place = place.cut_right(keys);
                ui.label(font, place, item.name, theme.text);
                ui.label(small, keys_place, item.keys, theme.muted);
                index += 1;
            }
        }
    }
}
