//! What all views share: the drawing context, scrolling and one line text fields.

pub mod chart;
pub mod chrome;
pub mod diff;
pub mod doc;
pub mod editor;
pub mod grid;
pub mod menu;
pub mod palette;
pub mod sidebar;

use crate::app::Action;
use crate::text::{Family, Font, TextEngine};
use crate::theme::Theme;
use kilat_core::canvas::{Canvas, Rect, with_alpha};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cursor {
    Arrow,
    Hand,
    Text,
    SizeH,
}

pub struct Hit {
    pub rect: Rect,
    pub action: Action,
    pub cursor: Cursor,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

pub struct Ui {
    pub canvas: Canvas,
    pub text: TextEngine,
    pub theme: &'static Theme,
    /// Pixels per 1/96 inch.
    pub scale: f32,
    pub code_size: f32,
    /// What can be clicked, in the order it was drawn. The last one that fits wins.
    pub hits: Vec<Hit>,
    pub mouse: (i32, i32),
    /// Off while something covers the part that is being drawn.
    pub hover: bool,
    /// The phase of the blinking caret, and whether the window has the focus.
    pub caret_on: bool,
    pub focused: bool,
    pub caret_rect: Rect,
    /// Something moves; draw the next frame too.
    pub animating: bool,
    /// What the thing under the mouse is: its place and a short text.
    pub tip: Option<(Rect, String)>,
    /// The time of the frame. All bands of a frame see the same time, so they fit together.
    pub now: Instant,
}

impl Ui {
    /// Converts a length at 100% scale to pixels.
    pub fn px(&self, value: f32) -> i32 {
        (value * self.scale).round() as i32
    }

    pub fn font(&mut self) -> Font {
        self.text.font(Family::Ui, 12.5 * self.scale, false, false)
    }

    pub fn small_font(&mut self) -> Font {
        self.text.font(Family::Ui, 11.5 * self.scale, false, false)
    }

    pub fn bold_font(&mut self) -> Font {
        self.text.font(Family::Ui, 12.5 * self.scale, true, false)
    }

    pub fn code_font(&mut self) -> Font {
        self.text
            .font(Family::Mono, self.code_size * self.scale, false, false)
    }

    pub fn bold_code_font(&mut self) -> Font {
        self.text
            .font(Family::Mono, self.code_size * self.scale, true, false)
    }

    pub fn row_height(&mut self) -> i32 {
        let font = self.code_font();
        (self.text.height(font) * 1.32).round() as i32
    }

    /// Makes a rect clickable. True when the mouse is over it.
    pub fn hit(&mut self, rect: Rect, action: Action, cursor: Cursor) -> bool {
        let hovered = self.is_over(rect);
        self.hits.push(Hit { rect, action, cursor });

        hovered
    }

    pub fn is_over(&self, rect: Rect) -> bool {
        self.hover && rect.contains(self.mouse.0, self.mouse.1)
    }

    /// Draws text centred in the height of `rect`, cut off with "…" when it is too wide.
    pub fn label(&mut self, font: Font, rect: Rect, text: &str, color: u32) -> f32 {
        let baseline = self.text.baseline(font, rect.y, rect.h);
        let x = rect.x as f32;

        if self.text.width(font, text) <= rect.w as f32 {
            return self.text.draw(&mut self.canvas, font, x, baseline, text, color);
        }

        let dots = self.text.width(font, "…");
        let mut end = self
            .text
            .offset_at(font, text, (rect.w as f32 - dots).max(0.0), 1.0);

        while end > 0 && self.text.width(font, &text[..end]) + dots > rect.w as f32 {
            end = text[..end].char_indices().next_back().map_or(0, |(i, _)| i);
        }

        let x = self
            .text
            .draw(&mut self.canvas, font, x, baseline, &text[..end], color);

        self.text.draw(&mut self.canvas, font, x, baseline, "…", color)
    }

    pub fn label_centered(&mut self, font: Font, rect: Rect, text: &str, color: u32) {
        let width = self.text.width(font, text).ceil() as i32;
        let x = rect.x + ((rect.w - width) / 2).max(0);
        self.label(font, Rect::new(x, rect.y, rect.right() - x, rect.h), text, color);
    }

    pub fn icon(&mut self, rect: Rect, icon: char, size: f32, color: u32) {
        let px = size * self.scale;
        self.text.draw_icon(&mut self.canvas, rect, icon, px, color);
    }

    /// A square button with an icon. `tip` says what it does.
    pub fn icon_button(&mut self, rect: Rect, icon: char, on: bool, action: Action, tip: &str) {
        let hovered = self.hit(rect, action, Cursor::Hand);

        if hovered {
            self.tip = Some((rect, tip.to_owned()));
        }

        let theme = self.theme;

        if hovered || on {
            let color = if on { theme.active } else { theme.hover };
            self.canvas.fill_round(rect, 5.0 * self.scale, color);
        }

        let color = if on || hovered { theme.text } else { theme.muted };
        // The cross fills its box more than the other icons do.
        let size = if icon == chrome::ICON_CLOSE { 9.0 } else { 13.0 };
        self.icon(rect, icon, size, color);
    }

    pub fn text_button(&mut self, rect: Rect, text: &str, primary: bool, action: Action) {
        let hovered = self.hit(rect, action, Cursor::Hand);
        let theme = self.theme;
        let radius = 5.0 * self.scale;

        if primary {
            self.canvas.fill_round(rect, radius, theme.accent);
        } else {
            self.canvas.stroke_round(rect, radius, 1.0, theme.border);
        }

        if hovered {
            self.canvas.fill_round(rect, radius, theme.hover);
        }

        let font = self.font();
        self.label_centered(
            font,
            rect,
            text,
            if primary { theme.on_accent } else { theme.text },
        );
    }

    /// The box behind palettes and dialogs, with a soft shadow.
    pub fn popup(&mut self, rect: Rect) {
        let theme = self.theme;
        let radius = 9.0 * self.scale;

        let shade = with_alpha(theme.shadow, if theme.dark { 120 } else { 46 });
        let below = self.px(4.0);
        let size = 18.0 * self.scale;
        self.canvas.shadow(rect.moved(0, below), radius, size, shade);
        self.canvas.fill_round(rect, radius, theme.popup);
        self.canvas.stroke_round(rect, radius, 1.0, theme.border);
    }

    /// Draws text with some of its bytes highlighted, for search results.
    pub fn label_marked(&mut self, font: Font, rect: Rect, text: &str, marks: &[u32], color: u32) -> f32 {
        let baseline = self.text.baseline(font, rect.y, rect.h);
        let accent = self.theme.accent;
        let old = self.canvas.push_clip(rect);
        let mut x = rect.x as f32;
        let mut start = 0;

        for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
            let end = i + c.len_utf8();
            let marked = i < text.len() && marks.binary_search(&(i as u32)).is_ok();

            if marked || i == text.len() {
                x = self
                    .text
                    .draw(&mut self.canvas, font, x, baseline, &text[start..i], color);

                if marked {
                    x = self
                        .text
                        .draw(&mut self.canvas, font, x, baseline, &text[i..end], accent);
                }

                start = end.min(text.len());
            }
        }

        self.canvas.set_clip(old);

        x
    }

    pub fn caret(&mut self, rect: Rect) {
        self.caret_rect = rect;

        if self.caret_on && self.focused {
            self.canvas.fill(rect, self.theme.accent);
        }
    }
}

/// A scroll position in pixels that glides to its target.
#[derive(Clone, Copy, Default, Debug)]
pub struct Scroll {
    pub x: f64,
    pub y: f64,
    target_x: f64,
    target_y: f64,
    max_x: f64,
    max_y: f64,
    view: Rect,
    last: Option<Instant>,
}

impl Scroll {
    /// Tells the size of the visible part and of the whole content, before drawing.
    pub fn set_size(&mut self, view: Rect, content_w: f64, content_h: f64) {
        self.view = view;
        self.max_x = (content_w - view.w as f64).max(0.0);
        self.max_y = (content_h - view.h as f64).max(0.0);
        self.target_x = self.target_x.clamp(0.0, self.max_x);
        self.target_y = self.target_y.clamp(0.0, self.max_y);
        self.x = self.x.clamp(0.0, self.max_x);
        self.y = self.y.clamp(0.0, self.max_y);
    }

    pub fn view(&self) -> Rect {
        self.view
    }

    pub fn wheel(&mut self, dx: f64, dy: f64, smooth: bool) {
        self.target_x = (self.target_x + dx).clamp(0.0, self.max_x);
        self.target_y = (self.target_y + dy).clamp(0.0, self.max_y);

        if !smooth {
            self.stop();
        }
    }

    pub fn jump_to(&mut self, x: f64, y: f64) {
        self.target_x = x.max(0.0);
        self.target_y = y.max(0.0);
        self.stop();
    }

    pub fn glide_to_y(&mut self, y: f64) {
        self.target_y = y.clamp(0.0, self.max_y);
    }

    fn stop(&mut self) {
        self.x = self.target_x;
        self.y = self.target_y;
        self.last = None;
    }

    /// Moves a step towards the target. True while it is not there yet.
    pub fn tick(&mut self, now: Instant) -> bool {
        let (dx, dy) = (self.target_x - self.x, self.target_y - self.y);

        if dx.abs() < 0.5 && dy.abs() < 0.5 {
            self.stop();
            return false;
        }

        if self.last == Some(now) {
            return true;
        }

        let elapsed = self
            .last
            .map_or(0.008, |last| (now - last).as_secs_f64().min(0.05));
        self.last = Some(now);
        let part = 1.0 - (-elapsed * 28.0).exp();
        self.x += dx * part;
        self.y += dy * part;

        true
    }

    /// Scrolls just enough to show the range `top..bottom`, with some room around it.
    pub fn reveal_y(&mut self, top: f64, bottom: f64, margin: f64) {
        let margin = margin.min((self.view.h as f64 - (bottom - top)).max(0.0) / 2.0);

        if top - margin < self.target_y {
            self.target_y = (top - margin).max(0.0);
        } else if bottom + margin > self.target_y + self.view.h as f64 {
            self.target_y = bottom + margin - self.view.h as f64;
        }
    }

    pub fn reveal_x(&mut self, left: f64, right: f64, margin: f64) {
        if left - margin < self.target_x {
            self.target_x = (left - margin).max(0.0);
        } else if right + margin > self.target_x + self.view.w as f64 {
            self.target_x = right + margin - self.view.w as f64;
        }
    }

    /// Draws the bars at the edges of the view and makes their thumbs draggable.
    pub fn draw_bars(&self, ui: &mut Ui, action: fn(bool) -> Action) {
        let thick = ui.px(11.0);
        let view = self.view;

        for vertical in [true, false] {
            let (max, at, length) = if vertical {
                (self.max_y, self.y, view.h as f64)
            } else {
                (self.max_x, self.x, view.w as f64)
            };

            if max < 1.0 || length < 40.0 {
                continue;
            }

            let size = (length * length / (length + max)).max(ui.px(crate::app::MIN_THUMB) as f64);
            let from = ((length - size) * (at / max)) as i32;
            let rect = if vertical {
                Rect::new(view.right() - thick, view.y + from, thick, size as i32)
            } else {
                Rect::new(view.x + from, view.bottom() - thick, size as i32, thick)
            };
            let track = if vertical {
                Rect::new(rect.x, view.y, thick, view.h)
            } else {
                Rect::new(view.x, rect.y, view.w, thick)
            };
            ui.hit(track, action(vertical), Cursor::Arrow);
            let hovered = ui.is_over(rect);
            let inset = if hovered { ui.px(2.0) } else { ui.px(3.0) };
            let thumb = rect.inset(inset);
            let color = ui.theme.scrollbar;
            ui.canvas
                .fill_round(thumb, thumb.w.min(thumb.h) as f32 / 2.0, color);

            if hovered {
                ui.canvas
                    .fill_round(thumb, thumb.w.min(thumb.h) as f32 / 2.0, color);
            }
        }
    }

    /// The largest position, and the length of the bar and of its thumb.
    fn bar(&self, vertical: bool, thumb_min: i32) -> (f64, f64, f64) {
        let (max, length) = if vertical {
            (self.max_y, self.view.h as f64)
        } else {
            (self.max_x, self.view.w as f64)
        };

        (
            max,
            length,
            (length * length / (length + max)).max(thumb_min as f64),
        )
    }

    /// A click on the bar next to the thumb brings the thumb there.
    pub fn press(&mut self, vertical: bool, at: (i32, i32), thumb_min: i32) {
        let (max, length, size) = self.bar(vertical, thumb_min);
        let (at, now) = if vertical {
            (at.1 - self.view.y, self.y)
        } else {
            (at.0 - self.view.x, self.x)
        };
        let from = (length - size) * (now / max.max(1.0));

        if (from..from + size).contains(&(at as f64)) {
            return;
        }

        self.drag(vertical, (at as f64 - from - size / 2.0) as i32, thumb_min);
    }

    /// Moves the content while the user drags a thumb by `delta` pixels.
    pub fn drag(&mut self, vertical: bool, delta: i32, thumb_min: i32) {
        let (max, length, size) = self.bar(vertical, thumb_min);
        let step = delta as f64 * max / (length - size).max(1.0);

        if vertical {
            self.target_y = (self.y + step).clamp(0.0, self.max_y);
        } else {
            self.target_x = (self.x + step).clamp(0.0, self.max_x);
        }

        self.stop();
    }
}

/// A text field that shows one line.
#[derive(Clone, Default, Debug)]
pub struct Input {
    pub text: String,
    /// Pasted text keeps its line ends. Otherwise only its first line counts.
    pub keep_lines: bool,
    caret: usize,
    anchor: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EditKey {
    Left,
    Right,
    WordLeft,
    WordRight,
    Home,
    End,
    Backspace,
    Delete,
    WordBackspace,
}

impl Input {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            keep_lines: false,
            caret: text.len(),
            anchor: 0,
        }
    }

    pub fn set(&mut self, text: &str) {
        *self = Self::new(text);
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    /// Selects a file name without its extension.
    pub fn select_stem(&mut self) {
        self.anchor = 0;
        self.caret = self
            .text
            .rfind('.')
            .filter(|at| *at > 0)
            .unwrap_or(self.text.len());
    }

    pub fn move_to_end(&mut self) {
        self.caret = self.text.len();
        self.anchor = self.caret;
    }

    fn range(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    pub fn selected(&self) -> &str {
        &self.text[self.range()]
    }

    pub fn insert(&mut self, text: &str) {
        let line = if self.keep_lines {
            text
        } else {
            text.lines().next().unwrap_or("")
        };
        let range = self.range();
        self.text.replace_range(range.clone(), line);
        self.caret = range.start + line.len();
        self.anchor = self.caret;
    }

    fn left(&self) -> usize {
        self.text[..self.caret]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn right(&self) -> usize {
        self.text[self.caret..]
            .chars()
            .next()
            .map_or(self.caret, |c| self.caret + c.len_utf8())
    }

    fn word(&self, forward: bool) -> usize {
        let word = |c: char| c.is_alphanumeric() || c == '_';

        if forward {
            let rest = &self.text[self.caret..];
            let skip = rest.find(word).unwrap_or(rest.len());
            let length = rest[skip..].find(|c| !word(c)).unwrap_or(rest.len() - skip);

            return self.caret + skip + length;
        }

        let rest = self.text[..self.caret].trim_end_matches(|c| !word(c));

        rest.trim_end_matches(word).len()
    }

    /// True when the text changed.
    pub fn key(&mut self, key: EditKey, extend: bool) -> bool {
        let empty = self.range().is_empty();
        let target = match key {
            EditKey::Left if !empty && !extend => self.range().start,
            EditKey::Right if !empty && !extend => self.range().end,
            EditKey::Left => self.left(),
            EditKey::Right => self.right(),
            EditKey::WordLeft => self.word(false),
            EditKey::WordRight => self.word(true),
            EditKey::Home => 0,
            EditKey::End => self.text.len(),
            EditKey::Backspace | EditKey::Delete | EditKey::WordBackspace => {
                if empty {
                    self.anchor = match key {
                        EditKey::Backspace => self.left(),
                        EditKey::Delete => self.right(),
                        _ => self.word(false),
                    };
                }

                let changed = !self.range().is_empty();
                self.insert("");

                return changed;
            }
        };
        self.caret = target;

        if !extend {
            self.anchor = target;
        }

        false
    }

    /// Puts the caret at a mouse position; `rect` is the one given to `draw`.
    pub fn click(&mut self, ui: &mut Ui, rect: Rect, x: i32, extend: bool) {
        let font = ui.font();
        let shift = self.shift(ui, rect);
        self.caret = ui
            .text
            .offset_at(font, &self.text, (x - rect.x) as f32 + shift, 1.0);

        if !extend {
            self.anchor = self.caret;
        }
    }

    /// How far a long text is moved to the left to keep the caret visible.
    fn shift(&self, ui: &mut Ui, rect: Rect) -> f32 {
        let font = ui.font();
        (ui.text.width(font, &self.text[..self.caret]) - rect.w as f32 + ui.px(2.0) as f32).max(0.0)
    }

    pub fn draw(&self, ui: &mut Ui, rect: Rect, hint: &str, focused: bool) {
        let font = ui.font();
        let theme = ui.theme;
        let old = ui.canvas.push_clip(rect);
        let baseline = ui.text.baseline(font, rect.y, rect.h);
        let x = rect.x as f32 - self.shift(ui, rect);
        let height = (ui.text.height(font) * 1.15) as i32;
        let top = rect.y + (rect.h - height) / 2;

        if self.text.is_empty() {
            ui.text.draw(&mut ui.canvas, font, x, baseline, hint, theme.faint);
        }

        if focused && self.anchor != self.caret {
            let range = self.range();
            let from = x + ui.text.width(font, &self.text[..range.start]);
            let width = ui.text.width(font, &self.text[range]);
            ui.canvas.fill(
                Rect::new(from as i32, top, width.ceil() as i32, height),
                theme.selection,
            );
        }

        ui.text
            .draw(&mut ui.canvas, font, x, baseline, &self.text, theme.text);

        if focused {
            let at = x + ui.text.width(font, &self.text[..self.caret]);
            let width = ui.px(1.5).max(1);
            ui.caret(Rect::new(at as i32, top, width, height));
        }

        ui.canvas.set_clip(old);
    }

    /// The field with its frame.
    pub fn draw_boxed(&self, ui: &mut Ui, rect: Rect, hint: &str, focused: bool) -> Rect {
        let theme = ui.theme;
        let radius = 5.0 * ui.scale;
        ui.canvas.fill_round(rect, radius, theme.input);
        ui.canvas.stroke_round(
            rect,
            radius,
            1.0,
            if focused { theme.accent } else { theme.border },
        );
        let pad = ui.px(8.0);
        let inner = Rect::new(rect.x + pad, rect.y, rect.w - 2 * pad, rect.h);
        self.draw(ui, inner, hint, focused);

        inner
    }
}
