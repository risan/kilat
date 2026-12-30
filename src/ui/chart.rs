//! Draws the charts of an Excel sheet.

use super::Ui;
use crate::text::Font;
use kilat_core::canvas::{Rect, mix, rgb};
use kilat_core::office::sheet::{Chart, ChartKind, Grouping, LegendPos, Plot, Series, format_number};
use std::f32::consts::{FRAC_PI_2, TAU};

/// The colours of Office, for series without their own.
const COLORS: [u32; 8] = [
    0x4E8EE0, 0xED7D31, 0x8A97A8, 0xF2B632, 0x5BB0C9, 0x6BB05A, 0xB06AB3, 0xD05A6E,
];

struct Axis {
    low: f64,
    high: f64,
    step: f64,
}

impl Axis {
    /// Round steps around the values. Bars and areas always start at zero.
    fn new(low: f64, high: f64, from_zero: bool) -> Self {
        let (mut low, mut high) = (low, high);

        if from_zero || (low > 0.0 && low < high * 0.84) || low == high {
            low = low.min(0.0);
            high = high.max(0.0);
        }

        if low == high {
            high = low + 1.0;
        }

        let raw = (high - low) / 5.0;
        let power = 10f64.powf(raw.log10().floor());
        let step = [1.0, 2.0, 2.5, 5.0, 10.0]
            .into_iter()
            .map(|m| m * power)
            .find(|s| *s >= raw)
            .unwrap_or(raw);

        Self {
            low: (low / step).floor() * step,
            high: (high / step).ceil() * step,
            step,
        }
    }

    fn part(&self, value: f64) -> f32 {
        ((value - self.low) / (self.high - self.low)).clamp(0.0, 1.0) as f32
    }

    fn ticks(&self) -> Vec<f64> {
        let count = ((self.high - self.low) / self.step).round() as usize;

        (0..=count.min(50))
            .map(|i| self.low + i as f64 * self.step)
            .collect()
    }
}

fn series_color(series: &Series, index: usize) -> u32 {
    rgb(series.color.unwrap_or(COLORS[index % COLORS.len()]))
}

fn point_color(series: &Series, point: usize) -> u32 {
    let own = series
        .point_colors
        .iter()
        .find(|p| p.0 == point as u32)
        .map(|p| p.1);

    rgb(own.unwrap_or(COLORS[point % COLORS.len()]))
}

pub fn draw(ui: &mut Ui, rect: Rect, chart: &Chart) {
    let theme = ui.theme;
    let radius = 6.0 * ui.scale;
    ui.canvas.fill_round(rect, radius, theme.popup);
    ui.canvas.stroke_round(rect, radius, 1.0, theme.border);

    if rect.w < ui.px(60.0) || rect.h < ui.px(50.0) {
        return;
    }

    let old = ui.canvas.push_clip(rect);
    let (font, bold) = (ui.small_font(), ui.bold_font());
    let mut area = rect.inset(ui.px(12.0));

    if !chart.title.is_empty() {
        let title = area.cut_top(ui.px(24.0));
        ui.label_centered(bold, title, &chart.title, theme.text);
        area.cut_top(ui.px(4.0));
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
        draw_axes_chart(ui, area, chart, font);
    }

    ui.canvas.set_clip(old);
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

fn draw_pie(ui: &mut Ui, area: Rect, plot: &Plot, font: Font) {
    let Some(series) = plot.series.first() else {
        return;
    };

    let total: f64 = series.values.iter().flatten().filter(|v| **v > 0.0).sum();
    let radius = area.w.min(area.h) as f32 / 2.0 - ui.px(6.0) as f32;

    if total <= 0.0 || radius < 5.0 {
        return;
    }

    let center = (
        area.x as f32 + area.w as f32 / 2.0,
        area.y as f32 + area.h as f32 / 2.0,
    );
    let hole = if plot.kind == ChartKind::Doughnut {
        radius * 0.55
    } else {
        0.0
    };
    let mut angle = -FRAC_PI_2;
    let point = |angle: f32, r: f32| (center.0 + angle.cos() * r, center.1 + angle.sin() * r);

    for (i, value) in series.values.iter().enumerate() {
        let part = (value.unwrap_or(0.0).max(0.0) / total) as f32;
        let end = angle + part * TAU;
        let steps = ((end - angle) * radius / 3.0).ceil().clamp(2.0, 400.0) as usize;
        let arc =
            |r: f32| (0..=steps).map(move |s| point(angle + (end - angle) * s as f32 / steps as f32, r));
        let mut shape: Vec<_> = arc(radius).collect();

        if hole > 0.0 {
            shape.extend(arc(hole).rev());
        } else {
            shape.push(center);
        }

        if part > 0.0 {
            ui.canvas
                .polygons(std::slice::from_ref(&shape), point_color(series, i));
            let edges = [point(angle, hole), point(angle, radius)];
            let gap = ui.theme.popup;
            ui.canvas.polyline(&edges, 1.5 * ui.scale, gap);
        }

        if part > 0.04 {
            let middle = (angle + end) / 2.0;
            let at = point(middle, if hole > 0.0 { radius * 0.78 } else { radius * 0.68 });
            let size = ui.px(50.0);
            let label = Rect::new(at.0 as i32 - size / 2, at.1 as i32 - size / 4, size, size / 2);
            ui.label_centered(font, label, &format!("{:.0}%", part * 100.0), 0xFFFFFFFF);
        }

        angle = end;
    }
}

/// The value of a point after stacking: where its bar starts and ends.
fn stacked(plot: &Plot, series: usize, point: usize) -> Option<(f64, f64)> {
    let value = plot.series[series].values.get(point).copied().flatten()?;

    if plot.grouping == Grouping::Clustered {
        return Some((0.0, value));
    }

    // Positive and negative values pile up on their own side of zero.
    let same_side = |v: &f64| (*v >= 0.0) == (value >= 0.0);
    let at = |s: &Series| s.values.get(point).copied().flatten();
    let below: f64 = plot.series[..series]
        .iter()
        .filter_map(at)
        .filter(same_side)
        .sum();

    if plot.grouping == Grouping::PercentStacked {
        let total: f64 = plot.series.iter().filter_map(at).map(f64::abs).sum();
        let total = if total == 0.0 { 1.0 } else { total };

        return Some((below / total, (below + value) / total));
    }

    Some((below, below + value))
}

fn value_axis(plots: &[&Plot]) -> Axis {
    let (mut low, mut high) = (f64::MAX, f64::MIN);
    let mut from_zero = false;

    for plot in plots {
        from_zero |= matches!(plot.kind, ChartKind::Column | ChartKind::Bar | ChartKind::Area);

        for series in 0..plot.series.len() {
            for point in 0..plot.series[series].values.len() {
                if let Some((from, to)) = stacked(plot, series, point).filter(|v| v.1.is_finite()) {
                    let from = if plot.grouping == Grouping::Clustered {
                        to
                    } else {
                        from
                    };
                    low = low.min(from).min(to);
                    high = high.max(from).max(to);
                }
            }
        }
    }

    if low > high {
        return Axis::new(0.0, 1.0, true);
    }

    Axis::new(low, high, from_zero)
}

fn draw_axes_chart(ui: &mut Ui, area: Rect, chart: &Chart, font: Font) {
    let theme = ui.theme;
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

    let primary: Vec<&Plot> = chart.plots.iter().filter(|p| !p.secondary_axis).collect();
    let second: Vec<&Plot> = chart.plots.iter().filter(|p| p.secondary_axis).collect();
    let primary = if primary.is_empty() {
        chart.plots.iter().collect()
    } else {
        primary
    };
    let axis = value_axis(&primary);
    let second_axis = (!second.is_empty() && second.len() < chart.plots.len()).then(|| value_axis(&second));
    let percent = primary.iter().any(|p| p.grouping == Grouping::PercentStacked);
    let number = |value: f64, step: f64| {
        if percent {
            format!("{:.0}%", value * 100.0)
        } else if chart.value_format.is_empty() || chart.value_format == "General" {
            let digits = (-step.log10().floor()).clamp(0.0, 6.0) as usize;
            short_number(value, digits)
        } else {
            format_number(value, &chart.value_format)
        }
    };
    let horizontal = primary.iter().any(|p| p.kind == ChartKind::Bar);
    let scatter = primary.iter().any(|p| p.kind == ChartKind::Scatter);
    let ticks: Vec<(f64, String)> = axis
        .ticks()
        .into_iter()
        .map(|t| (t, number(t, axis.step)))
        .collect();
    let widest = |ui: &mut Ui, texts: &mut dyn Iterator<Item = &str>| {
        texts.map(|t| ui.text.width(font, t)).fold(0.0, f32::max).ceil() as i32 + ui.px(8.0)
    };
    let names: Vec<String> = {
        let series = chart.plots.iter().flat_map(|p| &p.series);
        let longest = series.clone().map(|s| s.values.len()).max().unwrap_or(0);
        let named = series
            .max_by_key(|s| s.categories.len())
            .map(|s| s.categories.clone())
            .unwrap_or_default();

        (0..longest)
            .map(|i| named.get(i).cloned().unwrap_or_else(|| (i + 1).to_string()))
            .collect()
    };
    let line = mix(theme.popup, theme.muted, 60);

    if horizontal {
        let labels = area.cut_left(widest(ui, &mut names.iter().map(String::as_str)).min(area.w / 3));
        let bottom = area.cut_bottom(row);
        let labels = Rect::new(labels.x, area.y, labels.w, area.h);
        area.cut_right(ui.px(12.0));

        for (value, text) in &ticks {
            let x = area.x + (axis.part(*value) * area.w as f32) as i32;
            ui.canvas.fill(Rect::new(x, area.y, 1, area.h), line);
            let half = ui.px(40.0);
            ui.label_centered(
                font,
                Rect::new(x - half, bottom.y, 2 * half, bottom.h),
                text,
                theme.muted,
            );
        }

        let slot = area.h as f32 / names.len().max(1) as f32;
        let skip = (row as f32 / slot).ceil().max(1.0) as usize;

        for (i, name) in names.iter().enumerate().step_by(skip) {
            // The first category is at the bottom, as in Excel.
            let y = area.bottom() as f32 - (i as f32 + 0.5) * slot;
            let rect = Rect::new(labels.x, y as i32 - row / 2, labels.w - ui.px(6.0), row);
            let free = rect.w - ui.text.width(font, name) as i32;
            ui.label(
                font,
                Rect::new(rect.x + free.max(0), rect.y, rect.w - free.max(0), rect.h),
                name,
                theme.muted,
            );
        }

        let mut index = 0;

        for plot in &primary {
            draw_bars(ui, area, plot, &axis, names.len(), index, true);
            index += plot.series.len();
        }

        return;
    }

    let left = area.cut_left(widest(ui, &mut ticks.iter().map(|t| t.1.as_str())));

    if let Some(axis) = &second_axis {
        let ticks: Vec<(f64, String)> = axis
            .ticks()
            .into_iter()
            .map(|t| (t, number(t, axis.step)))
            .collect();
        let right = area.cut_right(widest(ui, &mut ticks.iter().map(|t| t.1.as_str())));
        let height = area.h - row;

        for (value, text) in &ticks {
            let y = area.y + height - (axis.part(*value) * height as f32) as i32;
            ui.label(
                font,
                Rect::new(right.x + ui.px(8.0), y - row / 2, right.w, row),
                text,
                theme.muted,
            );
        }
    }

    let bottom = area.cut_bottom(row);

    for (value, text) in &ticks {
        let y = area.bottom() - (axis.part(*value) * area.h as f32) as i32;
        ui.canvas.fill(Rect::new(area.x, y, area.w, 1), line);
        let width = ui.text.width(font, text) as i32;
        let place = Rect::new(left.right() - ui.px(8.0) - width, y - row / 2, width + 2, row);
        ui.label(font, place, text, theme.muted);
    }

    if scatter {
        draw_scatter(ui, area, bottom, &primary, &axis, font, row);
        return;
    }

    let slot = area.w as f32 / names.len().max(1) as f32;
    let label_w = widest(ui, &mut names.iter().map(String::as_str)).min(ui.px(110.0));
    let skip = (label_w as f32 / slot).ceil().max(1.0) as usize;

    for (i, name) in names.iter().enumerate().step_by(skip) {
        let x = area.x as f32 + (i as f32 + 0.5) * slot;
        let half = (label_w / 2).max((slot * skip as f32 / 2.0) as i32 - 2);
        ui.label_centered(
            font,
            Rect::new(x as i32 - half, bottom.y, 2 * half, bottom.h),
            name,
            theme.muted,
        );
    }

    // Bars first, so that lines stay visible in front of them.
    let mut first = Vec::new();
    let mut index = 0;

    for plot in &chart.plots {
        first.push((plot, index));
        index += plot.series.len();
    }

    first.sort_by_key(|(plot, _)| match plot.kind {
        ChartKind::Area => 0,
        ChartKind::Column | ChartKind::Bar => 1,
        _ => 2,
    });

    for (plot, index) in first {
        let axis = second_axis
            .as_ref()
            .filter(|_| plot.secondary_axis)
            .unwrap_or(&axis);

        if matches!(plot.kind, ChartKind::Column | ChartKind::Bar) {
            draw_bars(ui, area, plot, axis, names.len(), index, false);
        } else {
            draw_lines(ui, area, plot, axis, slot, index);
        }
    }
}

fn draw_bars(
    ui: &mut Ui,
    area: Rect,
    plot: &Plot,
    axis: &Axis,
    count: usize,
    first: usize,
    horizontal: bool,
) {
    let length = if horizontal { area.h } else { area.w } as f32;
    let slot = length / count.max(1) as f32;
    let side_by_side = if plot.grouping == Grouping::Clustered {
        plot.series.len().max(1)
    } else {
        1
    };
    let bar = slot * 0.68 / side_by_side as f32;

    for (s, series) in plot.series.iter().enumerate() {
        let color = series_color(series, first + s);

        for point in 0..series.values.len() {
            let Some((from, to)) = stacked(plot, s, point) else {
                continue;
            };

            let own = series
                .point_colors
                .iter()
                .find(|p| p.0 == point as u32)
                .map(|p| rgb(p.1));
            let place = if side_by_side > 1 { s } else { 0 };
            let start = point as f32 * slot + slot * 0.16 + place as f32 * bar;
            let (low, high) = (axis.part(from.min(to)), axis.part(from.max(to)));
            let gap = if bar > 6.0 && side_by_side > 1 { 1.0 } else { 0.0 };
            let (x0, x1, y0, y1) = if horizontal {
                let y = area.bottom() as f32 - start;
                let w = area.w as f32;
                (
                    area.x as f32 + low * w,
                    area.x as f32 + high * w,
                    y - bar + gap,
                    y,
                )
            } else {
                let (x, h) = (area.x as f32 + start, area.h as f32);
                (
                    x,
                    x + bar - gap,
                    area.bottom() as f32 - high * h,
                    area.bottom() as f32 - low * h,
                )
            };
            ui.canvas.polygons(
                &[vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)]],
                own.unwrap_or(color),
            );
        }
    }
}

fn draw_lines(ui: &mut Ui, area: Rect, plot: &Plot, axis: &Axis, slot: f32, first: usize) {
    let y_of = |v: f64| area.bottom() as f32 - axis.part(v) * area.h as f32;
    let x_of = |i: usize| area.x as f32 + (i as f32 + 0.5) * slot;

    // The upper areas of a stack are drawn first; the lower ones stay in front.
    for (s, series) in plot.series.iter().enumerate().rev() {
        let color = series_color(series, first + s);
        let mut runs: Vec<Vec<usize>> = vec![Vec::new()];

        // A line has a gap where a value is missing.
        for point in 0..series.values.len() {
            match stacked(plot, s, point) {
                Some(_) => runs.last_mut().unwrap().push(point),
                None => runs.push(Vec::new()),
            }
        }

        for run in runs.iter().filter(|r| !r.is_empty()) {
            let line: Vec<(f32, f32)> = run
                .iter()
                .map(|&i| (x_of(i), y_of(stacked(plot, s, i).unwrap().1)))
                .collect();

            if plot.kind == ChartKind::Area {
                let mut shape = line.clone();
                shape.extend(
                    run.iter()
                        .rev()
                        .map(|&i| (x_of(i), y_of(stacked(plot, s, i).unwrap().0))),
                );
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

fn draw_scatter(ui: &mut Ui, area: Rect, bottom: Rect, plots: &[&Plot], axis: &Axis, font: Font, row: i32) {
    let theme = ui.theme;
    let xs = || {
        plots
            .iter()
            .flat_map(|p| &p.series)
            .flat_map(|s| s.x.iter().flatten().copied())
    };
    let (low, high) = xs().fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(x), b.max(x)));
    let across = if low > high {
        Axis::new(0.0, 1.0, true)
    } else {
        Axis::new(low, high, false)
    };
    let digits = (-across.step.log10().floor()).clamp(0.0, 6.0) as usize;

    for tick in across.ticks() {
        let x = area.x + (across.part(tick) * area.w as f32) as i32;
        let half = ui.px(36.0);
        ui.canvas
            .fill(Rect::new(x, area.y, 1, area.h), mix(theme.popup, theme.muted, 40));
        ui.label_centered(
            font,
            Rect::new(x - half, bottom.y, 2 * half, row),
            &short_number(tick, digits),
            theme.muted,
        );
    }

    for (s, series) in plots.iter().flat_map(|p| &p.series).enumerate() {
        let color = series_color(series, s);

        for (i, value) in series.values.iter().enumerate() {
            let x = series.x.get(i).copied().flatten().unwrap_or((i + 1) as f64);

            if let Some(y) = value {
                let at = (
                    area.x as f32 + across.part(x) * area.w as f32,
                    area.bottom() as f32 - axis.part(*y) * area.h as f32,
                );
                ui.canvas.circle(at, 3.5 * ui.scale, color);
            }
        }
    }
}

/// 1500000 becomes "1.5M", so that the labels stay short.
fn short_number(value: f64, digits: usize) -> String {
    for (size, unit) in [(1e9, "B"), (1e6, "M")] {
        if value.abs() >= size {
            let text = format!("{:.2}", value / size);
            return format!("{}{unit}", text.trim_end_matches('0').trim_end_matches('.'));
        }
    }

    if digits == 0 {
        let whole = super::grid::group(value.abs().round() as u64);
        return if value <= -0.5 { format!("-{whole}") } else { whole };
    }

    format!("{value:.digits$}")
}
