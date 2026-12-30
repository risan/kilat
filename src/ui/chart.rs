//! Draws the charts of an Excel sheet.

use super::Ui;
use crate::text::Font;
use kilat_core::canvas::{Canvas, Image, Rect, mix, rgb};
use kilat_core::office::plot::{self, Axis, ChartView, Spot};
use kilat_core::office::sheet::{Anchor, Chart, ChartEnd, ChartKind, Grouping, LegendPos, Plot, Series};
use std::collections::HashSet;
use std::f32::consts::{FRAC_PI_2, TAU};

/// A larger picture than a whole screen is not kept.
const MAX_PIXELS: i64 = 8 << 20;
/// Of all charts that are on the screen together. A file can put hundreds on one spot, and each
/// would keep its picture.
pub const SHOWN_PIXELS: i64 = 4 * MAX_PIXELS;

/// Takes the pixels of a chart from `room`, unless it has too few left.
pub fn takes_room(room: &mut i64, width: i32, height: i32) -> bool {
    let pixels = (i64::from(width.max(0)) * i64::from(height.max(0))).min(MAX_PIXELS);
    if pixels > *room {
        return false;
    }

    *room -= pixels;
    true
}

/// Says where a chart is that there is no room for.
pub fn draw_left_out(ui: &mut Ui, rect: Rect) {
    let font = ui.small_font();
    let mut place = rect.inset(ui.px(6.0));
    let row = place.cut_top(ui.px(18.0));
    let color = ui.theme.muted;
    ui.label(font, row, "Not drawn: too many charts", color);
}

/// The colours of Office, for series without their own.
const COLORS: [u32; 8] = [
    0x4E8EE0, 0xED7D31, 0x8A97A8, 0xF2B632, 0x5BB0C9, 0x6BB05A, 0xB06AB3, 0xD05A6E,
];

fn series_color(series: &Series, index: usize) -> u32 {
    rgb(series.color.unwrap_or(COLORS[index % COLORS.len()]))
}

fn point_color(series: &Series, point: usize) -> u32 {
    rgb(plot::point_color(series, point as u32).unwrap_or(COLORS[point % COLORS.len()]))
}

/// A chart with its picture. The window is drawn in bands, so without the picture each frame would
/// draw the whole chart many times.
pub struct ChartBox {
    pub from: Anchor,
    pub to: ChartEnd,
    view: ChartView,
    /// The scale and the theme of the picture, and the picture itself.
    picture: Option<(f32, bool, Image)>,
}

impl ChartBox {
    pub fn new(chart: Chart) -> Self {
        Self {
            from: chart.from,
            to: chart.to,
            view: ChartView::new(chart),
            picture: None,
        }
    }

    /// Frees the picture of a chart that is out of sight.
    pub fn forget_picture(&mut self) {
        self.picture = None;
    }

    #[cfg(test)]
    pub fn has_picture(&self) -> bool {
        self.picture.is_some()
    }

    pub fn draw(&mut self, ui: &mut Ui, rect: Rect) {
        let theme = ui.theme;
        let radius = 6.0 * ui.scale;
        // Two filled boxes are much faster than a large frame, which looks at every pixel inside it.
        ui.canvas.fill_round(rect, radius, theme.border);
        ui.canvas.fill_round(rect.inset(1), radius - 1.0, theme.popup);

        if rect.w < ui.px(60.0) || rect.h < ui.px(50.0) {
            return;
        }

        // Inside the round corners.
        let inner = rect.inset(ui.px(3.0));

        if inner.w as i64 * inner.h as i64 > MAX_PIXELS {
            let old = ui.canvas.push_clip(inner);
            draw(ui, inner, &self.view);
            ui.canvas.set_clip(old);
            return;
        }

        let fits = |p: &&(f32, bool, Image)| {
            (p.0, p.1, p.2.width, p.2.height) == (ui.scale, theme.dark, inner.w, inner.h)
        };

        if self.picture.as_ref().filter(fits).is_none() {
            let mut canvas = Canvas::default();
            canvas.resize(inner.w, inner.h);
            canvas.set_band(0, inner.h);
            canvas.fill(canvas.bounds(), theme.popup);
            std::mem::swap(&mut ui.canvas, &mut canvas);
            draw(ui, Rect::new(0, 0, inner.w, inner.h), &self.view);
            std::mem::swap(&mut ui.canvas, &mut canvas);
            let image = Image {
                width: inner.w,
                height: inner.h,
                pixels: canvas.pixels().to_vec(),
            };
            self.picture = Some((ui.scale, theme.dark, image));
        }

        if let Some((.., image)) = &self.picture {
            ui.canvas.image(inner.x, inner.y, image);
        }
    }
}

fn draw(ui: &mut Ui, rect: Rect, view: &ChartView) {
    let theme = ui.theme;
    let chart = &view.chart;
    let (font, bold) = (ui.small_font(), ui.bold_font());
    let mut area = rect.inset(ui.px(9.0));

    if !chart.title.is_empty() {
        let title = area.cut_top(ui.px(24.0));
        ui.label_centered(bold, title, &chart.title, theme.text);
        area.cut_top(ui.px(4.0));
    }

    if let Some(note) = chart.unsupported {
        if chart.plots.iter().all(|p| p.series.is_empty()) {
            ui.label_centered(font, area, note, theme.muted);
            return;
        }

        let row = area.cut_bottom(ui.px(18.0));
        ui.label_centered(font, row, note, theme.muted);
    }

    let round = chart
        .plots
        .first()
        .is_some_and(|p| matches!(p.kind, ChartKind::Pie | ChartKind::Doughnut));

    if let Some(position) = chart.legend {
        draw_legend(ui, &mut area, chart, position, round, font);
    }

    if round {
        draw_pie(ui, area, &chart.plots[0], font);
    } else {
        draw_axes_chart(ui, area, view, font);
    }
}

fn draw_legend(ui: &mut Ui, area: &mut Rect, chart: &Chart, position: LegendPos, round: bool, font: Font) {
    let theme = ui.theme;
    let mut entries = Vec::new();

    if round {
        if let Some(series) = chart.plots[0].series.first() {
            for (i, name) in series.categories.iter().enumerate().take(30) {
                entries.push((name.clone(), point_color(series, i)));
            }
        }
    } else {
        for series in chart.plots.iter().flat_map(|p| &p.series) {
            entries.push((series.name.clone(), series_color(series, entries.len())));
        }
    }

    let row = ui.px(20.0);
    let widths: Vec<i32> = entries
        .iter()
        .map(|e| ui.text.width(font, &e.0).ceil() as i32 + ui.px(30.0))
        .collect();
    let widest = widths.iter().copied().max().unwrap_or(0).min(area.w / 3);
    let total: i32 = widths.iter().sum();

    if matches!(position, LegendPos::Left | LegendPos::Right) {
        let mut side = if position == LegendPos::Left {
            area.cut_left(widest)
        } else {
            area.cut_right(widest)
        };
        side.cut_top(((side.h - row * entries.len() as i32) / 2).max(0));

        for (name, color) in &entries {
            let place = side.cut_top(row);
            legend_entry(ui, place, name, *color, font, theme.muted);
        }

        return;
    }

    let mut line = if position == LegendPos::Top {
        area.cut_top(row)
    } else {
        area.cut_bottom(row)
    };
    line.cut_left(((line.w - total) / 2).max(0));

    for ((name, color), width) in entries.iter().zip(&widths) {
        let place = line.cut_left(*width);
        legend_entry(ui, place, name, *color, font, theme.muted);
    }
}

fn legend_entry(ui: &mut Ui, rect: Rect, name: &str, color: u32, font: Font, text: u32) {
    let size = ui.px(9.0);
    let mut rest = rect;
    rest.cut_left(ui.px(4.0));
    let dot = rest.cut_left(size);
    ui.canvas.fill_round(
        Rect::new(dot.x, dot.y + (dot.h - size) / 2, size, size),
        2.0 * ui.scale,
        color,
    );
    rest.cut_left(ui.px(5.0));
    ui.label(font, rest, name, text);
}

/// A pie shows its first series, a doughnut has a ring for each one, the first one inside.
fn draw_pie(ui: &mut Ui, area: Rect, plot: &Plot, font: Font) {
    let radius = area.w.min(area.h) as f32 / 2.0 - ui.px(6.0) as f32;

    if radius < 5.0 {
        return;
    }

    if plot.kind == ChartKind::Pie {
        if let Some(series) = plot.series.first() {
            draw_ring(ui, area, series, (0.0, radius), font);
        }

        return;
    }

    let hole = radius * 0.55;
    let thick = (radius - hole) / plot.series.len().max(1) as f32;

    for (i, series) in plot.series.iter().enumerate() {
        let inside = hole + i as f32 * thick;
        draw_ring(ui, area, series, (inside, inside + thick), font);
    }
}

fn draw_ring(ui: &mut Ui, area: Rect, series: &Series, (hole, radius): (f32, f32), font: Font) {
    let size = |value: &Option<f64>| value.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0);
    let total: f64 = series.values.iter().map(size).sum();

    if total <= 0.0 {
        return;
    }

    let center = (
        area.x as f32 + area.w as f32 / 2.0,
        area.y as f32 + area.h as f32 / 2.0,
    );
    let mut angle = -FRAC_PI_2;
    let point = |angle: f32, r: f32| (center.0 + angle.cos() * r, center.1 + angle.sin() * r);
    let gap = ui.theme.popup;
    let slice = |from: f32, to: f32| {
        let steps = ((to - from) * radius / 3.0).ceil().clamp(2.0, 400.0) as usize;
        let arc =
            move |r: f32| (0..=steps).map(move |s| point(from + (to - from) * s as f32 / steps as f32, r));
        let mut shape: Vec<_> = arc(radius).collect();

        if hole > 0.0 {
            shape.extend(arc(hole).rev());
        } else {
            shape.push(center);
        }

        (shape, arc(hole).collect::<Vec<_>>())
    };
    // Slices that are thinner than a pixel cannot be told apart, and a series can have millions.
    // Neighbouring ones are drawn as one grey slice.
    let mut thin_from = None;

    for (i, value) in series.values.iter().enumerate() {
        let part = (size(value) / total) as f32;

        if part <= 0.0 {
            continue;
        }

        let end = angle + part * TAU;

        if part * TAU * radius < 1.0 {
            thin_from.get_or_insert(angle);
            angle = end;
            continue;
        }

        if let Some(from) = thin_from.take() {
            ui.canvas.polygons(&[slice(from, angle).0], ui.theme.muted);
        }

        let (shape, inside) = slice(angle, end);
        ui.canvas.polygons(&[shape], point_color(series, i));
        let edges = [point(angle, hole), point(angle, radius)];
        ui.canvas.polyline(&edges, 1.5 * ui.scale, gap);

        if hole > 0.0 {
            ui.canvas.polyline(&inside, 1.5 * ui.scale, gap);
        }

        if part > 0.04 {
            let middle = if hole > 0.0 {
                (hole + radius) / 2.0
            } else {
                radius * 0.68
            };
            let at = point((angle + end) / 2.0, middle);
            let size = ui.px(50.0);
            let label = Rect::new(at.0 as i32 - size / 2, at.1 as i32 - size / 4, size, size / 2);
            ui.label_centered(font, label, &format!("{:.0}%", part * 100.0), 0xFFFFFFFF);
        }

        angle = end;
    }

    if let Some(from) = thin_from {
        ui.canvas.polygons(&[slice(from, angle).0], ui.theme.muted);
    }
}

/// Where the points of a chart are on the screen.
struct Frame {
    area: Rect,
    /// The room for one category.
    slot: f32,
    /// The bars go to the right, and the categories upwards.
    horizontal: bool,
}

impl Frame {
    /// `place` counts categories; `part` goes from 0 to 1 along the value axis.
    fn at(&self, place: f32, part: f32) -> (f32, f32) {
        let (left, bottom) = (self.area.x as f32, self.area.bottom() as f32);

        if self.horizontal {
            (left + part * self.area.w as f32, bottom - place * self.slot)
        } else {
            (left + place * self.slot, bottom - part * self.area.h as f32)
        }
    }
}

fn draw_axes_chart(ui: &mut Ui, area: Rect, view: &ChartView, font: Font) {
    let theme = ui.theme;
    let chart = &view.chart;
    let mut area = area;
    let row = ui.px(18.0);

    if !chart.x_title.is_empty() {
        let title = area.cut_bottom(row);
        ui.label_centered(font, title, &chart.x_title, theme.muted);
    }

    if !chart.y_title.is_empty() {
        let title = area.cut_top(row);
        ui.label(font, title, &chart.y_title, theme.muted);
    }

    let has = |kind: ChartKind| chart.plots.iter().any(|p| p.kind == kind);
    let horizontal = has(ChartKind::Bar);
    // Wider names are cut off anyway, so the first ones are enough.
    let names = (0..view.count.min(1000)).map(|i| view.category(i));
    let name_width = widest(ui, font, names);
    let line = mix(theme.popup, theme.muted, 60);

    if horizontal {
        let mut labels = area.cut_left(name_width.min(area.w / 3));
        area.cut_right(ui.px(12.0));

        // Points of a scatter plot are not on a horizontal value axis.
        if let Some(second) = view.second.as_ref().filter(|_| !has(ChartKind::Scatter)) {
            let top = area.cut_top(row);
            labels.cut_top(row);
            across_labels(ui, second, top, font);
        }

        let bottom = area.cut_bottom(row);
        labels.cut_bottom(row);

        for (value, _) in &view.axis.ticks {
            let x = area.x + (view.axis.part(*value) * area.w as f32) as i32;
            ui.canvas.fill(Rect::new(x, area.y, 1, area.h), line);
        }

        across_labels(ui, &view.axis, bottom, font);
        let slot = area.h as f32 / view.count.max(1) as f32;
        let skip = (row as f32 / slot).ceil().max(1.0) as usize;

        for i in (0..view.count).step_by(skip) {
            // The first category is at the bottom, as in Excel.
            let y = area.bottom() as f32 - (i as f32 + 0.5) * slot;
            let rect = Rect::new(labels.x, y as i32 - row / 2, labels.w - ui.px(6.0), row);
            label_right(ui, font, rect, &view.category(i));
        }
    } else {
        let width = widest(ui, font, view.axis.ticks.iter().map(|t| &t.1));
        let left = area.cut_left(width);

        if let Some(axis) = &view.second {
            let width = widest(ui, font, axis.ticks.iter().map(|t| &t.1));
            let right = area.cut_right(width);
            let height = area.h - row;

            for (value, text) in &axis.ticks {
                let y = area.y + height - (axis.part(*value) * height as f32) as i32;
                let place = Rect::new(right.x + ui.px(8.0), y - row / 2, right.w, row);
                ui.label(font, place, text, theme.muted);
            }
        }

        let bottom = area.cut_bottom(row);

        for (value, text) in &view.axis.ticks {
            let y = area.bottom() - (view.axis.part(*value) * area.h as f32) as i32;
            ui.canvas.fill(Rect::new(area.x, y, area.w, 1), line);
            let place = Rect::new(left.x, y - row / 2, left.w - ui.px(6.0), row);
            label_right(ui, font, place, text);
        }

        if let Some(across) = &view.across {
            for (value, _) in &across.ticks {
                let x = area.x + (across.part(*value) * area.w as f32) as i32;
                let color = mix(theme.popup, theme.muted, 40);
                ui.canvas.fill(Rect::new(x, area.y, 1, area.h), color);
            }

            across_labels(ui, across, bottom, font);
        } else {
            let slot = area.w as f32 / view.count.max(1) as f32;
            let label_w = name_width.min(ui.px(110.0));
            let skip = (label_w as f32 / slot).ceil().max(1.0) as usize;

            for i in (0..view.count).step_by(skip) {
                let x = area.x as f32 + (i as f32 + 0.5) * slot;
                let half = (label_w / 2).max((slot * skip as f32 / 2.0) as i32 - 2);
                let place = Rect::new(x as i32 - half, bottom.y, 2 * half, bottom.h);
                ui.label_centered(font, place, &view.category(i), theme.muted);
            }
        }
    }

    let length = if horizontal { area.h } else { area.w } as f32;
    let frame = Frame {
        area,
        slot: length / view.count.max(1) as f32,
        horizontal,
    };
    let mut order = Vec::new();
    let mut first = 0;

    for (plot, spots) in chart.plots.iter().zip(&view.spots) {
        order.push((plot, spots, first));
        first += plot.series.len();
    }

    // Bars first, so that lines stay visible in front of them.
    order.sort_by_key(|(plot, ..)| match plot.kind {
        ChartKind::Area => 0,
        ChartKind::Column | ChartKind::Bar => 1,
        _ => 2,
    });

    for (plot, spots, first) in order {
        let axis = view.second.as_ref().filter(|_| plot.secondary_axis);
        let axis = axis.unwrap_or(&view.axis);

        match plot.kind {
            ChartKind::Column | ChartKind::Bar => draw_bars(ui, &frame, plot, spots, axis, first),
            ChartKind::Scatter => draw_scatter(ui, &frame, view, plot, spots, axis, first),
            _ => draw_lines(ui, &frame, plot, spots, axis, first),
        }
    }
}

fn widest(ui: &mut Ui, font: Font, texts: impl Iterator<Item = impl AsRef<str>>) -> i32 {
    let widths = texts.map(|t| ui.text.width(font, t.as_ref()));
    widths.fold(0.0, f32::max).ceil() as i32 + ui.px(8.0)
}

fn label_right(ui: &mut Ui, font: Font, rect: Rect, text: &str) {
    let free = (rect.w - ui.text.width(font, text).ceil() as i32).max(0);
    let place = Rect::new(rect.x + free, rect.y, rect.w - free, rect.h);
    ui.label(font, place, text, ui.theme.muted);
}

/// The labels of an axis that goes to the right.
fn across_labels(ui: &mut Ui, axis: &Axis, row: Rect, font: Font) {
    let half = ui.px(40.0);

    for (value, text) in &axis.ticks {
        let x = row.x + (axis.part(*value) * row.w as f32) as i32;
        let place = Rect::new(x - half, row.y, 2 * half, row.h);
        ui.label_centered(font, place, text, ui.theme.muted);
    }
}

fn draw_bars(ui: &mut Ui, frame: &Frame, plot: &Plot, spots: &[Vec<Spot>], axis: &Axis, first: usize) {
    let side_by_side = if plot.grouping == Grouping::Clustered {
        plot.series.len().max(1)
    } else {
        1
    };
    let bar = 0.68 / side_by_side as f32;
    let gap = if bar * frame.slot > 6.0 && side_by_side > 1 {
        1.0 / frame.slot
    } else {
        0.0
    };

    for (s, (series, spots)) in plot.series.iter().zip(spots).enumerate() {
        let color = series_color(series, first + s);
        let place = if side_by_side > 1 { s } else { 0 };

        for spot in spots {
            let own = plot::point_color(series, spot.index).map(rgb);
            let start = spot.index as f32 + 0.16 + place as f32 * bar;
            let end = start + bar - gap;
            let (from, to) = (axis.part(spot.from), axis.part(spot.to));
            let shape = vec![
                frame.at(start, from),
                frame.at(end, from),
                frame.at(end, to),
                frame.at(start, to),
            ];
            ui.canvas.polygons(&[shape], own.unwrap_or(color));
        }
    }
}

fn draw_lines(ui: &mut Ui, frame: &Frame, plot: &Plot, spots: &[Vec<Spot>], axis: &Axis, first: usize) {
    // The upper areas of a stack are drawn first; the lower ones stay in front.
    for (s, (series, spots)) in plot.series.iter().zip(spots).enumerate().rev() {
        let color = series_color(series, first + s);

        // A line has a gap where a value is missing.
        for run in spots.chunk_by(|a, b| a.index + 1 == b.index) {
            let points = |value: fn(&Spot) -> f64| {
                let points = run
                    .iter()
                    .map(|spot| frame.at(spot.index as f32 + 0.5, axis.part(value(spot))));
                let points: Vec<_> = points.collect();

                if frame.horizontal { points } else { thin(points) }
            };
            let line = points(|spot| spot.to);

            if plot.kind == ChartKind::Area {
                let mut shape = line.clone();
                shape.extend(points(|spot| spot.from).into_iter().rev());
                ui.canvas.polygons(&[shape], mix(ui.theme.popup, color, 190));
            }

            ui.canvas.polyline(&line, 2.0 * ui.scale, color);

            if line.len() <= 30 && plot.kind == ChartKind::Line {
                for point in &line {
                    ui.canvas.circle(*point, 3.0 * ui.scale, color);
                }
            }
        }
    }
}

/// Of many points in one pixel column, the outer ones look the same as all of them.
fn thin(line: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    if line.len() < 4000 {
        return line;
    }

    let mut thinned = Vec::new();

    for column in line.chunk_by(|a, b| a.0 as i32 == b.0 as i32) {
        let by_height = |a: &&(f32, f32), b: &&(f32, f32)| a.1.total_cmp(&b.1);
        thinned.push(column[0]);
        thinned.extend(column.iter().min_by(by_height));
        thinned.extend(column.iter().max_by(by_height));
        thinned.extend(column.last());
    }

    thinned
}

fn draw_scatter(
    ui: &mut Ui,
    frame: &Frame,
    view: &ChartView,
    plot: &Plot,
    spots: &[Vec<Spot>],
    axis: &Axis,
    first: usize,
) {
    let area = frame.area;

    for (s, (series, spots)) in plot.series.iter().zip(spots).enumerate() {
        let color = series_color(series, first + s);
        let mut drawn = HashSet::new();

        for spot in spots {
            // Together with other plots, x counts the categories, or it is on the axis of the bars.
            let x = match &view.across {
                Some(across) => across.part(spot.x) * area.w as f32,
                None if frame.horizontal => view.axis.part(spot.x) * area.w as f32,
                None => ((spot.x as f32 - 0.5) * frame.slot).clamp(0.0, area.w as f32),
            };
            let at = (
                area.x as f32 + x,
                area.bottom() as f32 - axis.part(spot.to) * area.h as f32,
            );

            // Many points can share one pixel.
            if drawn.insert((at.0 as i32, at.1 as i32)) {
                ui.canvas.circle(at, 3.5 * ui.scale, color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::doc::tests::ui;
    use super::*;

    #[test]
    fn slices_that_are_too_thin_are_drawn_as_one() {
        let mut ui = ui(400, 400);
        let series = Series {
            values: vec![Some(1.0); 100_000],
            ..Series::default()
        };
        let font = ui.small_font();
        draw_ring(&mut ui, Rect::new(0, 0, 400, 400), &series, (0.0, 190.0), font);
        let grey = ui.theme.muted;

        for (x, y) in [(300, 200), (200, 300), (100, 200), (200, 100)] {
            assert_eq!(ui.canvas.pixels()[y * 400 + x], grey, "at {x},{y}");
        }
    }
}
