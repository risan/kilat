//! Two versions of a file next to each other.

use super::{Cursor, Scroll, Ui};
use crate::app::{Action, Cmd, ScrollId, file_title};
use kilat_core::canvas::{Rect, with_alpha};
use kilat_core::git;
use kilat_core::syntax::{Highlighter, Kind, Lang, Span, StateId};
use std::ops::Range;
use std::path::Path;

struct Side {
    text: String,
    lines: Vec<Range<u32>>,
    states: Vec<StateId>,
    highlighter: Highlighter,
}

impl Side {
    fn new(text: String, lang: Lang) -> Self {
        let mut lines = Vec::new();
        let mut start = 0;

        for line in text.split_inclusive('\n') {
            let body = line.trim_end_matches(['\n', '\r']);
            lines.push(start..start + body.len() as u32);
            start += line.len() as u32;
        }

        let mut highlighter = Highlighter::new(lang);
        let mut states = vec![StateId::default()];

        for line in &lines {
            let body = &text[line.start as usize..line.end as usize];
            let state = *states.last().unwrap();
            // Also for lines that are too long for colours: a comment may start or end in them.
            states.push(highlighter.state_after(state, body));
        }

        Self {
            text,
            lines,
            states,
            highlighter,
        }
    }

    fn line(&self, index: u32) -> &str {
        let line = &self.lines[index as usize];

        &self.text[line.start as usize..line.end as usize]
    }
}

#[derive(Clone, Copy)]
struct Row {
    old: Option<u32>,
    new: Option<u32>,
    changed: bool,
}

pub struct DiffView {
    name: String,
    sides: Option<[Side; 2]>,
    rows: Vec<Row>,
    /// First row of each group of changes.
    changes: Vec<usize>,
    /// The change that was shown last.
    current: usize,
    /// The texts are not the same, although no line changed.
    other_endings: bool,
    added: usize,
    removed: usize,
    pub scroll: Scroll,
    widest: f32,
    row_height: i32,
    /// Show the first change once the size of the view is known.
    start: bool,
}

impl DiffView {
    /// Computes everything that is slow, so call it on a background thread. None is not a text file.
    pub fn new(path: &Path, old: Option<String>, new: Option<String>) -> Self {
        let mut view = Self {
            name: file_title(path),
            sides: None,
            rows: Vec::new(),
            changes: Vec::new(),
            current: 0,
            other_endings: false,
            added: 0,
            removed: 0,
            scroll: Scroll::default(),
            widest: 0.0,
            row_height: 1,
            start: true,
        };
        let (Some(old), Some(new)) = (old, new) else {
            return view;
        };

        let hunks = git::diff(&old, &new);
        view.other_endings = hunks.is_empty() && old != new;
        let lang = Lang::detect(path, new.lines().next().unwrap_or(""));
        let sides = [Side::new(old, lang), Side::new(new, lang)];
        let (mut a, mut b) = (0, 0);

        for hunk in &hunks {
            while a < hunk.before.start && b < hunk.after.start {
                view.rows.push(Row {
                    old: Some(a),
                    new: Some(b),
                    changed: false,
                });
                a += 1;
                b += 1;
            }

            view.changes.push(view.rows.len());
            view.removed += hunk.before.len();
            view.added += hunk.after.len();

            for i in 0..hunk.before.len().max(hunk.after.len()) as u32 {
                let old = Some(hunk.before.start + i).filter(|l| *l < hunk.before.end);
                let new = Some(hunk.after.start + i).filter(|l| *l < hunk.after.end);
                view.rows.push(Row {
                    old,
                    new,
                    changed: true,
                });
            }

            (a, b) = (hunk.before.end, hunk.after.end);
        }

        while (a as usize) < sides[0].lines.len() && (b as usize) < sides[1].lines.len() {
            view.rows.push(Row {
                old: Some(a),
                new: Some(b),
                changed: false,
            });
            a += 1;
            b += 1;
        }

        view.sides = Some(sides);

        view
    }

    pub fn status(&self) -> String {
        match self.changes.len() {
            0 if self.other_endings => "Only line endings changed".to_owned(),
            1 => "1 change".to_owned(),
            n => format!("{n} changes"),
        }
    }

    pub fn go_to_change(&mut self, forward: bool) {
        let count = self.changes.len();

        if count == 0 {
            return;
        }

        let height = self.row_height as f64;
        let first = (self.scroll.y / height) as usize;
        let shown = first..first + (self.scroll.view().h as f64 / height) as usize;
        self.current = if shown.contains(&self.changes[self.current]) {
            (self.current + if forward { 1 } else { count - 1 }) % count
        } else {
            // The user scrolled away, so the next change counts from there.
            let below = self.changes.partition_point(|c| *c < first);
            (if forward { below } else { below + count - 1 }) % count
        };
        let row = self.changes[self.current];
        self.scroll.glide_to_y((row as f64 - 4.0).max(0.0) * height);
    }

    pub fn draw(&mut self, ui: &mut Ui, area: Rect) {
        let theme = ui.theme;
        let mut body = area;
        let bar = body.cut_top(ui.px(36.0));
        self.draw_bar(ui, bar);
        ui.hit(body, Action::View, Cursor::Arrow);
        let font = ui.code_font();
        self.row_height = ui.row_height();
        let height = self.row_height;

        if self.sides.is_none() || self.rows.is_empty() {
            let text = if self.sides.is_none() {
                "This is not a text file."
            } else {
                "Both versions are empty."
            };
            let font = ui.font();
            ui.label_centered(font, body, text, theme.muted);
            return;
        }

        let content = self.rows.len() as f64 * height as f64 + ui.px(24.0) as f64;
        let half = body.w / 2;
        let digits = self.rows.len().ilog10() + 1;
        let gutter = (digits.max(3) as f32 * ui.text.advance(font)) as i32 + ui.px(20.0);
        let text_w = (half - gutter).max(1);
        let extra = (self.widest as f64 + ui.px(40.0) as f64 - text_w as f64).max(0.0);
        self.scroll.set_size(body, body.w as f64 + extra, content);

        if std::mem::take(&mut self.start)
            && let Some(&row) = self.changes.first()
        {
            self.scroll
                .jump_to(0.0, (row as f64 - 4.0).max(0.0) * height as f64);
            self.scroll.set_size(body, body.w as f64 + extra, content);
        }

        ui.animating |= self.scroll.tick(ui.now);
        let old_clip = ui.canvas.push_clip(body);
        let first = (self.scroll.y / height as f64) as usize;
        let last = (first + (body.h / height) as usize + 2).min(self.rows.len());

        // The pass without pixels measures all lines, so that all bands have the same scroll bar.
        let measuring = ui.canvas.band().is_empty();

        for index in first..last {
            let row = self.rows[index];
            let y = body.y + (index as f64 * height as f64 - self.scroll.y).round() as i32;

            if !measuring
                && Rect::new(body.x, y, body.w, height)
                    .intersect(ui.canvas.clip())
                    .is_empty()
            {
                continue;
            }

            let Some(sides) = &mut self.sides else {
                break;
            };

            let words = match (row.changed, row.old, row.new) {
                (true, Some(a), Some(b)) => git::diff_words(sides[0].line(a), sides[1].line(b)),
                _ => Default::default(),
            };
            let halves = [
                (row.old, 0, theme.deleted, words.0),
                (row.new, half, theme.added, words.1),
            ];

            for (side, (line, shift, color, words)) in halves.into_iter().enumerate() {
                let rect = Rect::new(body.x + shift, y, half, height);
                let Some(line) = line else {
                    ui.canvas
                        .fill(rect, with_alpha(theme.shadow, if theme.dark { 45 } else { 10 }));
                    continue;
                };

                if row.changed {
                    ui.canvas
                        .fill(rect, with_alpha(color, if theme.dark { 30 } else { 34 }));
                }

                let width = draw_line(
                    ui,
                    &mut sides[side],
                    rect,
                    line,
                    (gutter, self.scroll.x as f32),
                    (color, &words),
                );
                self.widest = self.widest.max(width);
            }
        }

        ui.canvas
            .fill(Rect::new(body.x + half, body.y, 1, body.h), theme.border);
        ui.canvas.set_clip(old_clip);
        self.scroll
            .draw_bars(ui, |v| Action::Scrollbar(ScrollId::View, v));
    }

    fn draw_bar(&self, ui: &mut Ui, bar: Rect) {
        let theme = ui.theme;
        ui.canvas.fill(bar, theme.panel);
        ui.canvas
            .fill(Rect::new(bar.x, bar.bottom() - 1, bar.w, 1), theme.border);
        let (font, bold) = (ui.font(), ui.bold_font());
        let mut inner = bar;
        inner.cut_left(ui.px(14.0));
        inner.cut_right(ui.px(10.0));
        let size = ui.px(26.0);
        let middle = |r: Rect| Rect::new(r.x, bar.y + (bar.h - size) / 2, r.w, size);
        let open = middle(inner.cut_right(ui.px(80.0)));
        ui.text_button(open, "Open file", false, Action::OpenDiffFile);
        inner.cut_right(ui.px(8.0));

        for (icon, cmd, tip) in [
            ('\u{E70D}', Cmd::NextChange, "Next change (F7)"),
            ('\u{E70E}', Cmd::PreviousChange, "Previous change (Shift+F7)"),
        ] {
            let button = middle(inner.cut_right(size));
            ui.icon_button(button, icon, false, Action::Cmd(cmd), tip);
        }

        let x = ui.label(bold, inner, &self.name, theme.text);
        inner.cut_left(x as i32 - inner.x + ui.px(12.0));
        let x = ui.label(font, inner, &format!("+{}", self.added), theme.added);
        inner.cut_left(x as i32 - inner.x + ui.px(8.0));
        ui.label(font, inner, &format!("−{}", self.removed), theme.deleted);
    }
}

/// Draws one line of one side and returns the width of its text.
fn draw_line(
    ui: &mut Ui,
    side: &mut Side,
    rect: Rect,
    line: u32,
    place: (i32, f32),
    marks: (u32, &[Range<usize>]),
) -> f32 {
    let theme = ui.theme;
    let font = ui.code_font();
    let (gutter, scroll_x) = place;
    let tab = ui.text.advance(font) * 4.0;
    let baseline = ui.text.baseline(font, rect.y, rect.h);
    let number = (line + 1).to_string();
    let width = ui.text.width(font, &number);
    let old = ui.canvas.push_clip(rect);
    let x = (rect.x + gutter - ui.px(12.0)) as f32 - width;
    ui.text
        .draw(&mut ui.canvas, font, x, baseline, &number, theme.faint);
    ui.canvas
        .push_clip(Rect::new(rect.x + gutter, rect.y, rect.w - gutter, rect.h));

    let range = side.lines[line as usize].clone();
    let text = &side.text[range.start as usize..range.end as usize];
    let origin = (rect.x + gutter) as f32 - scroll_x;

    for mark in marks.1 {
        let from = origin + ui.text.width_from(font, &text[..mark.start], 0.0, tab);
        let to = origin + ui.text.width_from(font, &text[..mark.end], 0.0, tab);
        ui.canvas.fill(
            Rect::new(from as i32, rect.y, (to - from) as i32, rect.h),
            with_alpha(marks.0, 70),
        );
    }

    let mut spans = Vec::new();

    if text.len() > 20_000 {
        spans.push(Span {
            end: text.len() as u32,
            kind: Kind::Text,
        });
    } else {
        side.highlighter
            .line(side.states[line as usize], text, &mut spans);
    }

    let mut x = origin;
    let mut start = 0;

    for span in &spans {
        let end = span.end as usize;
        let color = theme.syntax(span.kind);
        x = ui.text.draw_tabs(
            &mut ui.canvas,
            font,
            (x, origin, tab),
            baseline,
            &text[start..end],
            color,
        );
        start = end;
    }

    ui.canvas.set_clip(old);

    x - origin
}
