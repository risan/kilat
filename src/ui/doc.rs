//! Shows a Word document as one long page.

use super::{Cursor, Mods, Scroll, Ui};
use crate::app::{Action, ScrollId};
use crate::text::{Family, Font};
use kilat_core::canvas::{Image, Rect, rgb, with_alpha};
use kilat_core::office::breaks;
use kilat_core::office::word::{Align, Block, Document, Inline, Paragraph, Table, TextStyle};
use regex::Regex;
use std::ops::Range;
use std::sync::Arc;

const PAPER: u32 = rgb(0xFFFFFF);
const INK: u32 = rgb(0x1F2329);
const LINK: u32 = rgb(0x1F5FBF);
/// Of the pictures that are kept in memory. No screen shows more at once.
const MAX_PIXELS: usize = 16 << 20;
/// Words in a document; more would take too much memory. It is about 8000 pages.
const MAX_CHUNKS: usize = 4_000_000;

/// Text with one style on one line. Positions are in pixels from the top left of the page.
struct Piece {
    x: f32,
    width: f32,
    text: Range<u32>,
    font: Font,
    color: u32,
    highlight: Option<u32>,
    underline: bool,
    strike: bool,
    /// Moves superscript up and subscript down.
    raise: f32,
    link: u32,
}

struct Line {
    y: f32,
    height: f32,
    baseline: f32,
    pieces: Range<u32>,
}

enum Shape {
    Fill(u32),
    Image(usize),
}

pub struct DocView {
    doc: Document,
    /// The text of the whole document; selections and matches are ranges in it.
    text: String,
    lines: Vec<Line>,
    pieces: Vec<Piece>,
    shapes: Vec<(f32, f32, f32, f32, Shape)>,
    links: Vec<Arc<str>>,
    height: f32,
    tallest: f32,
    /// The scale, the width of the text and the generation of the fonts.
    laid_out_for: (f32, i32, u32),
    /// Too long to show completely.
    cut: bool,
    /// Decoded pictures, by their number and size.
    images: Vec<(usize, (i32, i32), Option<Image>)>,
    pub scroll: Scroll,
    page: (i32, i32),
    selection: (usize, usize),
    reveal: Option<usize>,
}

/// A word, a tab or an image while a paragraph is laid out.
struct Chunk {
    text: Range<u32>,
    width: f32,
    /// Width without the blank at the end.
    solid: f32,
    style: TextStyle,
    font: Font,
    link: u32,
    /// A line may end before this chunk.
    can_break: bool,
    kind: ChunkKind,
}

#[derive(Clone, Copy, PartialEq)]
enum ChunkKind {
    Text,
    Tab,
    Break,
    Image(usize, f32),
}

impl DocView {
    pub fn new(doc: Document) -> Self {
        Self {
            doc,
            text: String::new(),
            lines: Vec::new(),
            pieces: Vec::new(),
            shapes: Vec::new(),
            links: Vec::new(),
            height: 0.0,
            tallest: 0.0,
            laid_out_for: (0.0, 0, 0),
            cut: false,
            images: Vec::new(),
            scroll: Scroll::default(),
            page: (0, 0),
            selection: (0, 0),
            reveal: None,
        }
    }

    pub fn status(&self) -> String {
        if self.cut {
            return "Word document, read-only, too long to show completely".to_owned();
        }

        // The message about it goes away; this stays as long as the document is open.
        match &self.doc.warning {
            Some(warning) => format!("Word document, read-only. {warning}"),
            None => "Word document, read-only".to_owned(),
        }
    }

    fn layout(&mut self, ui: &mut Ui, width: i32) {
        let key = (ui.scale, width, ui.text.generation);

        if self.laid_out_for == key {
            return;
        }

        let kept = if self.height > 0.0 {
            self.scroll.y / self.height as f64
        } else {
            0.0
        };
        self.laid_out_for = key;
        self.text.clear();
        self.lines.clear();
        self.pieces.clear();
        self.shapes.clear();
        self.links.clear();
        let blocks = std::mem::take(&mut self.doc.blocks);
        let mut layout = Layout {
            ui,
            view: self,
            pt: 0.0,
            chunks_left: MAX_CHUNKS,
        };
        layout.pt = layout.ui.scale * 96.0 / 72.0;
        let bottom = layout.blocks(&blocks, 0.0, 0.0, width as f32);
        self.cut = layout.chunks_left == 0;
        self.doc.blocks = blocks;

        // The text now ends somewhere else.
        if self.cut {
            self.selection = (0, 0);
        }

        self.height = bottom;
        self.tallest = self.lines.iter().map(|l| l.height).fold(0.0, f32::max);
        // Cells of a table row are laid out one after the other, but drawing goes from top to bottom.
        self.lines.sort_by(|a, b| a.y.total_cmp(&b.y));
        self.scroll.jump_to(0.0, kept * self.height as f64);
    }

    pub fn draw(&mut self, ui: &mut Ui, area: Rect) {
        let theme = ui.theme;
        ui.canvas.fill(area, theme.title);
        ui.hit(area, Action::View, Cursor::Text);
        let pt = ui.scale * 96.0 / 72.0;
        let margin = ui.px(64.0).min(area.w / 12);
        let gap = ui.px(20.0);
        let page_w = ((self.doc.text_width * pt) as i32 + 2 * margin)
            .min(area.w - ui.px(24.0))
            .max(ui.px(120.0));
        self.layout(ui, page_w - 2 * margin);
        let height = self.height as i32 + 2 * margin + 2 * gap;
        self.scroll.set_size(area, 0.0, height as f64);

        if let Some(offset) = self.reveal.take()
            && let Some(line) = self.line_of(offset)
        {
            let y = (self.lines[line].y as i32 + margin + gap) as f64;
            self.scroll
                .reveal_y(y, y + self.lines[line].height as f64, area.h as f64 * 0.3);
        }

        ui.animating |= self.scroll.tick(ui.now);
        let old = ui.canvas.push_clip(area);
        let top = area.y - self.scroll.y.round() as i32;
        let paper = Rect::new(
            area.x + (area.w - page_w) / 2,
            top + gap,
            page_w,
            height - 2 * gap,
        );
        ui.canvas.fill(paper.inset(-1), theme.border);
        ui.canvas.fill(paper, PAPER);
        let (left, top) = (paper.x + margin, paper.y + margin);
        self.page = (left, top);
        let clip = ui.canvas.clip();
        let from = (clip.y - top) as f32;
        let to = (clip.bottom() - top) as f32;

        for i in 0..self.shapes.len() {
            let (x, y, w, h, ref shape) = self.shapes[i];

            if y + h < from || y > to {
                continue;
            }

            let (x, y) = (left + x.round() as i32, top + y.round() as i32);

            match *shape {
                Shape::Fill(color) => ui.canvas.fill(
                    Rect::new(x, y, (w.round() as i32).max(1), (h.round() as i32).max(1)),
                    color,
                ),
                Shape::Image(image) => self.draw_image(ui, image, (x, y), (w as i32, h as i32)),
            }
        }

        let first = self.lines.partition_point(|l| l.y + self.tallest < from);
        let (sel_from, sel_to) = (
            self.selection.0.min(self.selection.1),
            self.selection.0.max(self.selection.1),
        );
        let selection = with_alpha(rgb(0x4C8DF6), 90);

        for line in self.lines[first..].iter().take_while(|l| l.y < to) {
            for piece in &self.pieces[line.pieces.start as usize..line.pieces.end as usize] {
                let text = &self.text[piece.text.start as usize..piece.text.end as usize];
                let x = left as f32 + piece.x;
                let baseline = top + (line.y + line.baseline - piece.raise).round() as i32;
                let row = Rect::new(
                    x as i32,
                    top + line.y as i32,
                    piece.width.ceil() as i32,
                    line.height as i32,
                );

                if let Some(color) = piece.highlight {
                    ui.canvas.fill(row, rgb(color));
                }

                let a = sel_from.clamp(piece.text.start as usize, piece.text.end as usize)
                    - piece.text.start as usize;
                let b = sel_to.clamp(piece.text.start as usize, piece.text.end as usize)
                    - piece.text.start as usize;

                if a < b {
                    let from = x + ui.text.width(piece.font, &text[..a]);
                    let width = ui.text.width(piece.font, &text[a..b]);
                    ui.canvas.fill(
                        Rect::new(from as i32, row.y, width.ceil() as i32, row.h),
                        selection,
                    );
                }

                ui.text
                    .draw(&mut ui.canvas, piece.font, x, baseline, text, piece.color);
                let thick = ui.px(1.0).max(1);

                if piece.underline {
                    ui.canvas.fill(
                        Rect::new(x as i32, baseline + ui.px(2.0), piece.width as i32, thick),
                        piece.color,
                    );
                }

                if piece.strike {
                    let y = baseline - (ui.text.ascent(piece.font) * 0.3) as i32;
                    ui.canvas
                        .fill(Rect::new(x as i32, y, piece.width as i32, thick), piece.color);
                }
            }
        }

        ui.canvas.set_clip(old);
        self.scroll
            .draw_bars(ui, |v| Action::Scrollbar(ScrollId::View, v));
    }

    fn draw_image(&mut self, ui: &mut Ui, image: usize, at: (i32, i32), size: (i32, i32)) {
        let known = self.images.iter().position(|i| (i.0, i.1) == (image, size));
        let index = known.unwrap_or_else(|| {
            let decoded = self
                .doc
                .images
                .get(image)
                .and_then(|b| crate::win::decode_image(b, size.0, size.1));
            self.images.push((image, size, decoded));

            while self.images.len() > 1 && self.image_pixels() > MAX_PIXELS {
                self.images.remove(0);
            }

            self.images.len() - 1
        });

        match &self.images[index].2 {
            Some(image) => ui.canvas.image(at.0, at.1, image),
            None => ui
                .canvas
                .frame(Rect::new(at.0, at.1, size.0, size.1), rgb(0xC8CCD4)),
        }
    }

    fn image_pixels(&self) -> usize {
        let images = self.images.iter().filter_map(|i| i.2.as_ref());
        images.map(|i| i.pixels.len()).sum()
    }

    // ---- Selection

    fn line_of(&self, offset: usize) -> Option<usize> {
        self.lines.iter().position(|l| {
            self.pieces[l.pieces.start as usize..l.pieces.end as usize]
                .iter()
                .any(|p| (p.text.start as usize..=p.text.end as usize).contains(&offset))
        })
    }

    /// The text offset nearest to a point, and the piece that is exactly under it.
    fn offset_at(&self, ui: &mut Ui, x: i32, y: i32) -> (usize, Option<&Piece>) {
        let (x, y) = ((x - self.page.0) as f32, (y - self.page.1) as f32);
        let mut best = (f32::MAX, 0, None);
        let first = self
            .lines
            .partition_point(|l| l.y + self.tallest < y)
            .saturating_sub(3);

        for line in self.lines[first..]
            .iter()
            .take_while(|l| l.y < y + self.tallest * 2.0)
        {
            let dy = (line.y - y).max(y - line.y - line.height).max(0.0);

            for piece in &self.pieces[line.pieces.start as usize..line.pieces.end as usize] {
                let dx = (piece.x - x).max(x - piece.x - piece.width).max(0.0);
                let distance = dy * 1000.0 + dx;

                if distance < best.0 {
                    let text = &self.text[piece.text.start as usize..piece.text.end as usize];
                    let at = ui.text.offset_at(piece.font, text, x - piece.x, 1e9);
                    best = (
                        distance,
                        piece.text.start as usize + at,
                        (distance == 0.0).then_some(piece),
                    );
                }
            }
        }

        (best.1, best.2)
    }

    /// The mouse can move between a change of the fonts and the next frame.
    fn renew_fonts(&mut self, ui: &mut Ui) {
        if self.laid_out_for.2 != ui.text.generation {
            self.layout(ui, self.laid_out_for.1);
        }
    }

    /// Starts a selection. Returns the link when the user Ctrl+clicks one.
    pub fn mouse_down(&mut self, ui: &mut Ui, x: i32, y: i32, clicks: u32, mods: Mods) -> Option<String> {
        self.renew_fonts(ui);
        let (offset, piece) = self.offset_at(ui, x, y);

        if mods.ctrl
            && let Some(link) = piece.and_then(|p| self.links.get((p.link as usize).checked_sub(1)?))
        {
            return Some(link.to_string());
        }

        let word = |c: char| c.is_alphanumeric();
        let bounds = match clicks {
            1 => None,
            2 => {
                let from = self.text[..offset].trim_end_matches(word).len();
                let rest = &self.text[offset..];
                Some((from, offset + rest.find(|c| !word(c)).unwrap_or(rest.len())))
            }
            _ => {
                let from = self.text[..offset].rfind('\n').map_or(0, |i| i + 1);
                Some((
                    from,
                    self.text[offset..]
                        .find('\n')
                        .map_or(self.text.len(), |i| offset + i),
                ))
            }
        };
        self.selection = match bounds {
            Some(bounds) => bounds,
            None if mods.shift => (self.selection.0, offset),
            None => (offset, offset),
        };

        None
    }

    pub fn mouse_drag(&mut self, ui: &mut Ui, x: i32, y: i32) {
        self.renew_fonts(ui);
        self.selection.1 = self.offset_at(ui, x, y).0;
    }

    pub fn mouse_up(&mut self) {}

    pub fn select_all(&mut self) {
        self.selection = (0, self.text.len());
    }

    pub fn copy(&self) -> String {
        let (a, b) = self.selection;

        self.text[a.min(b)..a.max(b)].replace('\n', "\r\n")
    }

    /// Selects the next match. False when there is none.
    pub fn find(&mut self, _ui: &mut Ui, pattern: &Regex, forward: bool, stay: bool) -> bool {
        let (a, b) = (
            self.selection.0.min(self.selection.1),
            self.selection.0.max(self.selection.1),
        );
        // A long document can have millions of matches, so they are looked at one at a time.
        let mut found = pattern.find_iter(&self.text).filter(|m| !m.is_empty());
        let hit = if forward {
            let from = if stay { a } else { b };
            let first = found.next();
            let next = first
                .filter(|m| m.start() >= from)
                .or_else(|| found.find(|m| m.start() >= from));
            next.or(first)
        } else {
            let (mut before, mut last) = (None, None);

            for m in found {
                if m.end() <= a {
                    before = Some(m);
                } else if before.is_some() {
                    break;
                }

                last = Some(m);
            }

            before.or(last)
        };
        let Some(hit) = hit.map(|m| m.range()) else {
            return false;
        };

        self.selection = (hit.start, hit.end);
        self.reveal = Some(hit.start);

        true
    }
}

struct Layout<'a> {
    ui: &'a mut Ui,
    view: &'a mut DocView,
    /// Pixels per point.
    pt: f32,
    chunks_left: usize,
}

impl Layout<'_> {
    /// Places blocks below each other and returns the bottom.
    fn blocks(&mut self, blocks: &[Block], x: f32, y: f32, width: f32) -> f32 {
        let mut y = y;
        let mut space = 0.0;

        for block in blocks {
            if self.chunks_left == 0 {
                break;
            }

            match block {
                Block::Paragraph(p) => {
                    // The larger one of two distances counts, as in Word's HTML-like styles.
                    y += (p.space_before * self.pt).max(space);
                    y = self.paragraph(p, x, y, width);
                    space = p.space_after * self.pt;
                }
                Block::Table(table) => {
                    y = self.table(table, x, y + space, width);
                    space = 6.0 * self.pt;
                }
                Block::PageBreak => {
                    y += space + 14.0 * self.pt;
                    let line = Shape::Fill(rgb(0xD9DDE3));
                    self.view.shapes.push((x, y, width, self.ui.px(1.0) as f32, line));
                    y += 14.0 * self.pt;
                    space = 0.0;
                }
            }
        }

        y + space
    }

    fn font(&mut self, style: &TextStyle) -> Font {
        let family = if style.monospace {
            Family::Mono
        } else if style.serif {
            Family::Serif
        } else {
            Family::Ui
        };
        let size = if style.script == 0 {
            style.size
        } else {
            style.size * 0.65
        };

        self.ui
            .text
            .font(family, size.clamp(1.0, 400.0) * self.pt, style.bold, style.italic)
    }

    fn text_chunks(
        &mut self,
        text: &str,
        style: &TextStyle,
        link: u32,
        (can_break, room): (bool, f32),
        chunks: &mut Vec<Chunk>,
    ) {
        let font = self.font(style);
        let mut can_break = can_break;

        for word in breaks::parts(text) {
            let too_wide = self.ui.text.width(font, word.trim_end_matches(' ')) > room;
            let mut rest = word;

            while !rest.is_empty() {
                if self.chunks_left == 0 {
                    return;
                }

                let piece;
                (piece, rest) = if too_wide {
                    breaks::split_first(rest, room, |letter| self.ui.text.width(font, letter))
                } else {
                    (rest, "")
                };
                self.chunks_left -= 1;
                let start = self.view.text.len() as u32;
                self.view.text.push_str(piece);
                chunks.push(Chunk {
                    text: start..start + piece.len() as u32,
                    width: self.ui.text.width(font, piece),
                    solid: self.ui.text.width(font, piece.trim_end_matches(' ')),
                    style: *style,
                    font,
                    link,
                    can_break,
                    kind: ChunkKind::Text,
                });
                can_break = true;
            }
        }
    }

    /// `room` is the width of the narrowest line.
    fn chunks(&mut self, p: &Paragraph, room: f32) -> Vec<Chunk> {
        let mut chunks: Vec<Chunk> = Vec::new();

        for inline in &p.content {
            match inline {
                Inline::Text { text, style, link } => {
                    let link = match link {
                        Some(link) => {
                            if self.view.links.last() != Some(link) {
                                self.view.links.push(link.clone());
                            }

                            self.view.links.len() as u32
                        }
                        None => 0,
                    };
                    // Two styles inside one word must stay together.
                    let after_blank = self.view.text.ends_with([' ', '\n', '\t']) || chunks.is_empty();
                    self.text_chunks(text, style, link, (after_blank, room), &mut chunks);
                }
                Inline::Tab | Inline::LineBreak => {
                    let start = self.view.text.len() as u32;
                    let tab = matches!(inline, Inline::Tab);
                    self.view.text.push(if tab { '\t' } else { '\n' });
                    let style = chunks.last().map(|c| c.style).unwrap_or_default();
                    let font = self.font(&style);
                    let kind = if tab { ChunkKind::Tab } else { ChunkKind::Break };
                    chunks.push(Chunk {
                        text: start..start + 1,
                        width: 0.0,
                        solid: 0.0,
                        style,
                        font,
                        link: 0,
                        can_break: true,
                        kind,
                    });
                }
                Inline::Image { image, width, height } => {
                    let start = self.view.text.len() as u32;
                    let style = TextStyle::default();
                    let font = self.font(&style);
                    chunks.push(Chunk {
                        text: start..start,
                        width: width * self.pt,
                        solid: width * self.pt,
                        style,
                        font,
                        link: 0,
                        can_break: true,
                        kind: ChunkKind::Image(*image, height * self.pt),
                    });
                }
            }
        }

        chunks
    }

    fn paragraph(&mut self, p: &Paragraph, x: f32, y: f32, width: f32) -> f32 {
        let top = y;
        let mut y = y;
        let left = x + p.indent_left * self.pt;
        let right = x + width - p.indent_right * self.pt;
        let shape_at = self.view.shapes.len();
        let mut first_indent = p.indent_first * self.pt;

        if let Some(marker) = &p.marker {
            let mut style = p.marker_style;
            style.underline = false;
            let font = self.font(&style);
            let marker_width = self.ui.text.width(font, marker);
            let marker_x = (left + first_indent).max(x);
            // The text starts at the indent, or later when the marker needs the room.
            first_indent = (marker_x + marker_width + 4.0 * self.pt - left).max(0.0);
            let start = self.view.text.len() as u32;
            self.view.text.push_str(marker);
            let end = self.view.text.len() as u32;
            self.view.text.push(' ');
            let piece = Piece {
                x: marker_x,
                width: marker_width,
                text: start..end,
                font,
                color: style.color.map_or(INK, rgb),
                highlight: None,
                underline: false,
                strike: false,
                raise: 0.0,
                link: 0,
            };
            self.view.pieces.push(piece);
        }

        let marker_pieces = p.marker.is_some() as u32;
        let room = (right - left - first_indent.max(0.0)).max(20.0);
        let chunks = self.chunks(p, room);
        let mut from = 0;
        let mut first = true;

        while from < chunks.len() || first {
            let start_x = if first { left + first_indent } else { left };
            let room = (right - start_x).max(20.0);
            let (to, placed) = self.fit(&chunks, from, room);
            let extra = if first { marker_pieces } else { 0 };
            let last = to >= chunks.len() || chunks[to - 1].kind == ChunkKind::Break;
            y = self.place_line(p, &chunks[from..to], &placed, (start_x, y, room), last, extra);
            from = to;
            first = false;
        }

        if let Some(shade) = p.shade {
            let shape = (
                x + p.indent_left * self.pt,
                top,
                width - p.indent_left * self.pt,
                y - top,
                Shape::Fill(rgb(shade)),
            );
            self.view.shapes.insert(shape_at, shape);
        }

        self.view.text.push('\n');

        y
    }

    /// Takes as many chunks as fit in a line. Returns the end and the x of each chunk.
    fn fit(&mut self, chunks: &[Chunk], from: usize, room: f32) -> (usize, Vec<f32>) {
        let mut placed = Vec::new();
        let mut x = 0.0;
        let mut at = from;

        while at < chunks.len() {
            let chunk = &chunks[at];

            if chunk.kind == ChunkKind::Tab {
                let stop = 36.0 * self.pt;
                placed.push(x);
                x = ((x / stop + 0.01).floor() + 1.0) * stop;
                at += 1;
                continue;
            }

            if x + chunk.solid > room && at > from {
                // Go back to the last place where the line may end, if there is one.
                if let Some(end) = (from + 1..=at).rev().find(|i| chunks[*i].can_break) {
                    placed.truncate(end - from);
                    at = end;
                }

                break;
            }

            placed.push(x);
            x += chunk.width;
            at += 1;

            if chunk.kind == ChunkKind::Break {
                break;
            }
        }

        (at, placed)
    }

    fn place_line(
        &mut self,
        p: &Paragraph,
        chunks: &[Chunk],
        placed: &[f32],
        place: (f32, f32, f32),
        last: bool,
        marker_pieces: u32,
    ) -> f32 {
        let (left, y, room) = place;
        let mut ascent = 0.0f32;
        let mut descent = 0.0f32;

        for chunk in chunks {
            match chunk.kind {
                ChunkKind::Image(_, height) => {
                    ascent = ascent.max(self.image_size(chunk.width, height, room).1)
                }
                _ => {
                    let font_ascent = self.ui.text.ascent(chunk.font);
                    ascent = ascent.max(font_ascent);
                    descent = descent.max(self.ui.text.height(chunk.font) - font_ascent);
                }
            }
        }

        if chunks.is_empty() {
            let font = self.font(&p.marker_style);
            ascent = self.ui.text.ascent(font);
            descent = self.ui.text.height(font) - ascent;
        }

        let has_image = chunks.iter().any(|c| matches!(c.kind, ChunkKind::Image(..)));
        let spacing = if has_image {
            1.0
        } else {
            p.line_spacing.clamp(0.5, 10.0)
        };
        let height = (ascent + descent) * spacing;
        let baseline = (height - ascent - descent) / 2.0 + ascent;
        let used = chunks.last().zip(placed.last()).map_or(0.0, |(c, x)| x + c.solid);
        let free = (room - used).max(0.0);
        let shift = match p.align {
            Align::Center => free / 2.0,
            Align::Right => free,
            _ => 0.0,
        };
        let gaps = chunks.iter().skip(1).filter(|c| c.can_break).count();
        let stretch = if p.align == Align::Justify && !last && gaps > 0 {
            free / gaps as f32
        } else {
            0.0
        };
        let mut wider = 0.0;
        let first_piece = self.view.pieces.len() as u32 - marker_pieces;

        for (i, (chunk, at)) in chunks.iter().zip(placed).enumerate() {
            if i > 0 && chunk.can_break {
                wider += stretch;
            }

            let x = left + shift + at + wider;

            if let ChunkKind::Image(image, height) = chunk.kind {
                let (w, h) = self.image_size(chunk.width, height, room);
                self.view
                    .shapes
                    .push((x, y + baseline - h, w, h, Shape::Image(image)));
                continue;
            }

            let style = &chunk.style;
            let color = match (style.color, chunk.link) {
                (Some(color), _) => rgb(color),
                (None, 0) => INK,
                _ => LINK,
            };
            let width = if chunk.kind == ChunkKind::Text {
                chunk.width
            } else {
                0.0
            };

            // Words of the same style become one piece, which saves memory.
            if stretch == 0.0
                && self.view.pieces.len() as u32 > first_piece + marker_pieces
                && let Some(previous) = self.view.pieces.last_mut()
                && previous.text.end == chunk.text.start
                && chunk.kind == ChunkKind::Text
                && (previous.font, previous.color, previous.link) == (chunk.font, color, chunk.link)
                && (previous.highlight, previous.underline, previous.strike)
                    == (style.highlight, style.underline, style.strike)
                && (previous.x + previous.width - x).abs() < 0.5
            {
                previous.text.end = chunk.text.end;
                previous.width += width;
                continue;
            }

            self.view.pieces.push(Piece {
                x,
                width,
                // The line break and the tab themselves are not drawn.
                text: if chunk.kind == ChunkKind::Text {
                    chunk.text.clone()
                } else {
                    chunk.text.start..chunk.text.start
                },
                font: chunk.font,
                color,
                highlight: style.highlight,
                underline: style.underline || (chunk.link > 0 && style.color.is_none()),
                strike: style.strike,
                raise: match style.script {
                    1 => ascent * 0.35,
                    -1 => -ascent * 0.12,
                    _ => 0.0,
                },
                link: chunk.link,
            });
        }

        let pieces = first_piece..self.view.pieces.len() as u32;
        self.view.lines.push(Line {
            y,
            height,
            baseline,
            pieces,
        });

        y + height
    }

    /// Shrinks a picture that is wider than the page.
    fn image_size(&self, width: f32, height: f32, room: f32) -> (f32, f32) {
        let scale = (room / width.max(1.0)).min(1.0);

        (width * scale, height * scale)
    }

    fn table(&mut self, table: &Table, x: f32, y: f32, width: f32) -> f32 {
        let columns = table
            .rows
            .iter()
            .map(|r| r.iter().map(|c| c.col_span.max(1) as usize).sum())
            .max()
            .unwrap_or(0)
            .max(table.columns.len());
        let mut widths: Vec<f32> = (0..columns)
            .map(|i| table.columns.get(i).copied().unwrap_or(0.0) * self.pt)
            .collect();
        let total: f32 = widths.iter().sum();

        if total < 1.0 || widths.iter().any(|w| *w < 1.0) {
            widths = vec![width / columns.max(1) as f32; columns];
        } else if total > width {
            widths.iter_mut().for_each(|w| *w *= width / total);
        }

        let pad = (5.4 * self.pt, 2.5 * self.pt);
        let line = self.ui.px(1.0).max(1) as f32;
        let color = rgb(0xB9BFC9);
        let mut y = y;

        for row in &table.rows {
            let shapes_at = self.view.shapes.len();
            let mut bottom = y + 8.0 * self.pt;
            let mut left = x;
            let mut column = 0;
            let mut cells = Vec::new();

            for cell in row {
                let span = cell.col_span.max(1) as usize;
                let cell_width: f32 = widths[column.min(columns)..(column + span).min(columns)]
                    .iter()
                    .sum();

                if !cell.merged_above {
                    let inner = (cell_width - 2.0 * pad.0).max(10.0);
                    bottom = bottom.max(self.blocks(&cell.blocks, left + pad.0, y + pad.1, inner) + pad.1);
                }

                // A tab between cells makes the copied text a table again.
                if self.view.text.ends_with('\n') {
                    self.view.text.pop();
                }

                self.view.text.push('\t');
                cells.push((left, cell_width, cell.shade, cell.merged_above));
                left += cell_width;
                column += span;
            }

            if self.view.text.ends_with('\t') {
                self.view.text.pop();
            }

            self.view.text.push('\n');
            let mut shapes = Vec::new();

            for (left, cell_width, shade, merged) in cells {
                let height = bottom - y;

                if let Some(shade) = shade {
                    shapes.push((left, y, cell_width, height, Shape::Fill(rgb(shade))));
                }

                if table.borders {
                    shapes.push((left, y, line, height, Shape::Fill(color)));
                    shapes.push((left + cell_width, y, line, height, Shape::Fill(color)));
                    shapes.push((left, bottom, cell_width + line, line, Shape::Fill(color)));

                    if !merged {
                        shapes.push((left, y, cell_width + line, line, Shape::Fill(color)));
                    }
                }
            }

            // Shades belong behind pictures and inner tables.
            self.view.shapes.splice(shapes_at..shapes_at, shapes);
            y = bottom;
        }

        y
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::text::TextEngine;
    use kilat_core::canvas::Canvas;
    use kilat_core::office::word::{self, TableCell};
    use std::path::{Path, PathBuf};

    pub fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/office")
            .join(name)
    }

    pub fn ui(width: i32, height: i32) -> Ui {
        let _ = unsafe {
            use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
            CoInitializeEx(None, COINIT_MULTITHREADED)
        };
        let mut canvas = Canvas::default();
        canvas.resize(width, height);
        canvas.set_band(0, height);

        Ui {
            canvas,
            text: TextEngine::new().unwrap(),
            theme: &crate::theme::DARK,
            scale: 1.0,
            code_size: 14.0,
            hits: Vec::new(),
            mouse: (0, 0),
            hover: false,
            caret_on: false,
            focused: false,
            caret_rect: Rect::default(),
            tip: None,
            animating: false,
            now: std::time::Instant::now(),
        }
    }

    fn paragraph(content: Vec<Inline>) -> Block {
        Block::Paragraph(Paragraph {
            content,
            line_spacing: 1.0,
            ..Paragraph::default()
        })
    }

    fn text(text: &str) -> Block {
        paragraph(vec![Inline::Text {
            text: text.to_owned(),
            style: TextStyle::default(),
            link: None,
        }])
    }

    fn view(blocks: Vec<Block>, images: Vec<Arc<[u8]>>) -> DocView {
        DocView::new(Document {
            blocks,
            images,
            text_width: 300.0,
            warning: None,
        })
    }

    #[test]
    fn long_words_stay_inside_the_page_and_its_cells() {
        let mut ui = ui(800, 600);
        let long = format!("https://example.com/{}", "path".repeat(60));
        let ideographs = "日本語の文章".repeat(40);
        let cell = TableCell {
            blocks: vec![text(&long)],
            col_span: 1,
            ..TableCell::default()
        };
        let table = Block::Table(Table {
            columns: vec![100.0, 200.0],
            rows: vec![vec![cell.clone(), cell]],
            borders: true,
        });
        let mut view = view(vec![text(&long), text(&ideographs), table], Vec::new());
        view.draw(&mut ui, Rect::new(0, 0, 800, 600));
        let width = view.laid_out_for.1 as f32;
        let cell_end = width / 3.0;
        assert!(view.pieces.iter().all(|p| p.x + p.width <= width + 1.0));
        assert!(
            view.pieces
                .iter()
                .all(|p| p.x >= cell_end || p.x < 5.0 || p.x + p.width <= cell_end)
        );
        assert!(view.lines.len() > 10);
        assert!(view.text.starts_with(&long) && view.text.contains(&ideographs));
    }

    #[test]
    fn find_goes_round_the_document() {
        let mut ui = ui(800, 600);
        let mut view = view(vec![text("ab ab ab")], Vec::new());
        view.draw(&mut ui, Rect::new(0, 0, 800, 600));
        let pattern = Regex::new("ab").unwrap();
        let mut next = |view: &mut DocView, forward, stay| {
            assert!(view.find(&mut ui, &pattern, forward, stay));
            view.selection.0
        };
        assert_eq!(next(&mut view, true, true), 0);
        assert_eq!(next(&mut view, true, true), 0);
        assert_eq!(next(&mut view, true, false), 3);
        assert_eq!(next(&mut view, true, false), 6);
        assert_eq!(next(&mut view, true, false), 0);
        assert_eq!(next(&mut view, false, false), 6);
        assert_eq!(next(&mut view, false, false), 3);
        assert_eq!(next(&mut view, false, false), 0);
    }

    #[test]
    fn new_fonts_give_a_new_layout() {
        let mut ui = ui(800, 600);
        let mut view = view(vec![text("some words")], Vec::new());
        ui.code_font();
        ui.small_font();
        view.draw(&mut ui, Rect::new(0, 0, 800, 600));
        ui.text.clear();
        view.mouse_down(&mut ui, 300, 100, 1, Mods::default());
        ui.text.clear();
        view.draw(&mut ui, Rect::new(0, 0, 800, 600));
        let size = TextStyle::default().size * 96.0 / 72.0;
        assert!(view.pieces[0].font == ui.text.font(Family::Ui, size, false, false));
    }

    #[test]
    fn one_image_can_have_two_heights() {
        let mut ui = ui(800, 600);
        let images = word::open(&fixture("sample.docx")).unwrap().images;
        let image = |height| {
            paragraph(vec![Inline::Image {
                image: 0,
                width: 60.0,
                height,
            }])
        };
        let mut view = view(vec![image(30.0), image(90.0)], images);
        view.draw(&mut ui, Rect::new(0, 0, 800, 600));
        let sizes: Vec<_> = view
            .images
            .iter()
            .map(|i| i.2.as_ref().map(|i| (i.width, i.height)))
            .collect();
        assert_eq!(sizes, [Some((80, 40)), Some((80, 120))]);
    }
}
