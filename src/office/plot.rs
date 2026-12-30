//! Makes a chart ready for drawing: the place of each point, and the axes with their labels.

use super::sheet::{Chart, ChartKind, Grouping, Plot, Series, format_number};

/// A point that has a value. On its value axis it reaches from `from` to `to`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    /// The number of the category.
    pub index: u32,
    /// The x value of a scatter chart.
    pub x: f64,
    pub from: f64,
    pub to: f64,
}

#[derive(Debug)]
pub struct Axis {
    low: f64,
    high: f64,
    step: f64,
    /// The values that get a line, and their labels.
    pub ticks: Vec<(f64, String)>,
}

pub struct ChartView {
    pub chart: Chart,
    /// The points of each series of each plot.
    pub spots: Vec<Vec<Vec<Spot>>>,
    pub axis: Axis,
    /// The value axis of the plots with `secondary_axis`.
    pub second: Option<Axis>,
    /// The x axis of a chart that has only scatter plots.
    pub across: Option<Axis>,
    /// How many categories there are.
    pub count: usize,
    /// The plot and the series with the names of the categories.
    named: Option<(usize, usize)>,
}

impl Axis {
    /// Round steps around the values. Bars and areas always start at zero.
    fn new(low: f64, high: f64, from_zero: bool) -> Axis {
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
        let steps = [1.0, 2.0, 2.5, 5.0, 10.0].map(|factor| factor * power);
        let step = steps.into_iter().find(|step| *step >= raw).unwrap_or(raw);

        Axis {
            low: (low / step).floor() * step,
            high: (high / step).ceil() * step,
            step,
            ticks: Vec::new(),
        }
    }

    fn with_labels(mut self, label: impl Fn(f64, f64) -> String) -> Axis {
        let first = (self.low / self.step).round();
        let count = (self.high / self.step).round() - first;
        self.ticks = (0..=count.min(50.0) as usize)
            .map(|index| (first + index as f64) * self.step)
            .map(|value| (value, label(value, self.step)))
            .collect();

        self
    }

    /// Where a value is, from 0 at the start of the axis to 1 at its end.
    pub fn part(&self, value: f64) -> f32 {
        ((value - self.low) / (self.high - self.low)).clamp(0.0, 1.0) as f32
    }
}

impl ChartView {
    pub fn new(mut chart: Chart) -> ChartView {
        for series in chart.plots.iter_mut().flat_map(|plot| &mut plot.series) {
            series.point_colors.sort_by_key(|color| color.0);
        }

        let spots: Vec<_> = chart.plots.iter().map(spots_of).collect();
        let value_axis = |secondary: bool, format: &str| {
            let plots = chart.plots.iter().zip(&spots);
            let plots = plots.filter(|(plot, _)| plot.secondary_axis == secondary);
            let percent = plots
                .clone()
                .any(|(plot, _)| plot.grouping == Grouping::PercentStacked);

            let label = |value, step| value_label(value, step, percent, format, chart.date1904);
            value_axis(plots).with_labels(label)
        };
        let axis = value_axis(false, &chart.value_format);
        let has_second = chart.plots.iter().any(|plot| plot.secondary_axis);
        let second = has_second.then(|| value_axis(true, &chart.second_format));
        let is_scatter = chart.plots.iter().all(|plot| plot.kind == ChartKind::Scatter);
        let across = is_scatter.then(|| {
            let all = spots.iter().flatten().flatten().map(|spot| spot.x);

            axis_around(all, false)
                .with_labels(|value, step| value_label(value, step, false, "General", false))
        });
        let series = || {
            let plots = chart.plots.iter().enumerate();
            plots.flat_map(|(at, plot)| {
                plot.series
                    .iter()
                    .enumerate()
                    .map(move |(s, series)| (at, s, series))
            })
        };
        let named = series().max_by_key(|(.., series)| series.categories.len());

        ChartView {
            axis,
            second,
            across,
            count: series()
                .map(|(.., series)| series.values.len())
                .max()
                .unwrap_or(0),
            named: named.map(|(plot, series, _)| (plot, series)),
            spots,
            chart,
        }
    }

    pub fn category(&self, index: usize) -> String {
        let named = self
            .named
            .map(|(plot, series)| &self.chart.plots[plot].series[series]);
        let name = named.and_then(|series| series.categories.get(index));

        name.map_or_else(|| (index + 1).to_string(), String::clone)
    }
}

/// The colour of a single point.
pub fn point_color(series: &Series, index: u32) -> Option<u32> {
    let colors = &series.point_colors;
    let at = colors.binary_search_by_key(&index, |color| color.0).ok()?;

    Some(colors[at].1)
}

fn spots_of(plot: &Plot) -> Vec<Vec<Spot>> {
    let count = plot.series.iter().map(|series| series.values.len()).max();
    let stacked = plot.grouping != Grouping::Clustered;
    let sums = vec![0.0; count.filter(|_| stacked).unwrap_or(0)];
    // Positive and negative values pile up on their own side of zero.
    let (mut above, mut below, mut totals) = (sums.clone(), sums.clone(), sums);
    let finite = |value: &Option<f64>| value.filter(|value| value.is_finite());
    if plot.grouping == Grouping::PercentStacked {
        for series in &plot.series {
            for (total, value) in totals.iter_mut().zip(&series.values) {
                *total += finite(value).map_or(0.0, f64::abs);
            }
        }
    }

    let mut all = Vec::new();
    for series in &plot.series {
        let mut spots = Vec::new();
        for (index, value) in series.values.iter().enumerate() {
            let x = if series.numbered || plot.kind != ChartKind::Scatter {
                Some((index + 1) as f64)
            } else {
                series.x.get(index).and_then(finite)
            };
            let (Some(value), Some(x)) = (finite(value), x) else {
                continue;
            };

            let (mut from, mut to) = (0.0, value);
            if stacked {
                let sum = if value < 0.0 {
                    &mut below[index]
                } else {
                    &mut above[index]
                };
                from = *sum;
                *sum += value;
                to = *sum;
            }

            if plot.grouping == Grouping::PercentStacked && totals[index] > 0.0 {
                from /= totals[index];
                to /= totals[index];
            }

            spots.push(Spot {
                index: index as u32,
                x,
                from,
                to,
            });
        }

        all.push(spots);
    }

    all
}

fn value_axis<'a>(plots: impl Iterator<Item = (&'a Plot, &'a Vec<Vec<Spot>>)> + Clone) -> Axis {
    let from_zero = plots
        .clone()
        .any(|(plot, _)| matches!(plot.kind, ChartKind::Column | ChartKind::Bar | ChartKind::Area));
    let ends = plots.flat_map(|(plot, spots)| {
        let stacked = plot.grouping != Grouping::Clustered;
        let spots = spots.iter().flatten();
        spots.flat_map(move |spot| [Some(spot.to), stacked.then_some(spot.from)])
    });

    axis_around(ends.flatten(), from_zero)
}

fn axis_around(values: impl Iterator<Item = f64>, from_zero: bool) -> Axis {
    let (low, high) = values.fold((f64::MAX, f64::MIN), |(low, high), value| {
        (low.min(value), high.max(value))
    });
    if low > high {
        return Axis::new(0.0, 1.0, true);
    }

    Axis::new(low, high, from_zero)
}

fn value_label(value: f64, step: f64, percent: bool, format: &str, date1904: bool) -> String {
    if percent {
        return format!("{:.*}%", decimals(step * 100.0), value * 100.0);
    }

    if format != "General" {
        return format_number(value, format, date1904);
    }

    // 1500000 becomes "1.5M", so that the labels stay short, if they still differ then.
    for (size, unit) in [(1e9, "B"), (1e6, "M")] {
        if value.abs() >= size && step >= size / 100.0 {
            let text = format!("{:.2}", value / size);
            return format!("{}{unit}", text.trim_end_matches('0').trim_end_matches('.'));
        }
    }

    if step < 1e-6 {
        return format_number(value, "General", false);
    }

    match decimals(step) {
        0 => format_number(value, "#,##0", false),
        count => format_number(value, &format!("#,##0.{}", "0".repeat(count)), false),
    }
}

/// How many decimals a step needs, so that all labels are exact.
fn decimals(step: f64) -> usize {
    let is_whole = |count: &usize| {
        let scaled = step * 10f64.powi(*count as i32);
        (scaled - scaled.round()).abs() < scaled * 1e-6
    };

    (0..6).find(is_whole).unwrap_or(6)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office::sheet::{Anchor, ChartEnd};

    fn series(values: &[Option<f64>]) -> Series {
        Series {
            values: values.to_vec(),
            ..Series::default()
        }
    }

    fn plot(kind: ChartKind, grouping: Grouping, series: Vec<Series>) -> Plot {
        Plot {
            kind,
            grouping,
            secondary_axis: false,
            series,
        }
    }

    fn view(plots: Vec<Plot>) -> ChartView {
        ChartView::new(Chart {
            from: Anchor::default(),
            to: ChartEnd::Size(100.0, 100.0),
            title: String::new(),
            x_title: String::new(),
            y_title: String::new(),
            legend: None,
            value_format: "General".into(),
            second_format: "0%".into(),
            date1904: false,
            plots,
            unsupported: None,
        })
    }

    fn labels(axis: &Axis) -> Vec<&str> {
        axis.ticks.iter().map(|tick| tick.1.as_str()).collect()
    }

    fn ends(spots: &[Spot]) -> Vec<(f64, f64)> {
        spots.iter().map(|spot| (spot.from, spot.to)).collect()
    }

    #[test]
    fn a_scatter_point_without_x_is_left_out() {
        let mut points = series(&[Some(4.0), Some(8.0), Some(12.0), None]);
        points.x = vec![Some(10.0), Some(20.0), None, Some(40.0)];
        let view = view(vec![plot(ChartKind::Scatter, Grouping::Clustered, vec![points])]);
        let xs: Vec<_> = view.spots[0][0].iter().map(|spot| spot.x).collect();
        assert_eq!(xs, [10.0, 20.0]);
        assert_eq!(
            labels(view.across.as_ref().unwrap()),
            ["0", "5", "10", "15", "20"]
        );
    }

    #[test]
    fn scatter_points_without_any_x_fit_on_their_axis() {
        let mut points = series(&[Some(4.0), None, Some(12.0)]);
        points.numbered = true;
        let view = view(vec![plot(ChartKind::Scatter, Grouping::Clustered, vec![points])]);
        let across = view.across.as_ref().unwrap();
        let parts: Vec<_> = view.spots[0][0].iter().map(|spot| across.part(spot.x)).collect();
        assert!(
            parts[0] > 0.0 && parts[0] < parts[1] && parts[1] <= 1.0,
            "{parts:?}"
        );
    }

    /// The file has x values, but none of them can be read.
    #[test]
    fn scatter_points_get_no_invented_x() {
        let points = series(&[Some(4.0), Some(8.0)]);
        let view = view(vec![plot(ChartKind::Scatter, Grouping::Clustered, vec![points])]);
        assert!(view.spots[0][0].is_empty());
    }

    #[test]
    fn the_second_axis_has_its_own_labels() {
        let bars = plot(
            ChartKind::Column,
            Grouping::Clustered,
            vec![series(&[Some(1000.0)])],
        );
        let mut line = plot(
            ChartKind::Line,
            Grouping::Clustered,
            vec![series(&[Some(0.1), Some(0.5)])],
        );
        line.secondary_axis = true;
        let view = view(vec![bars, line]);
        assert_eq!(labels(&view.axis), ["0", "200", "400", "600", "800", "1,000"]);
        assert_eq!(
            labels(view.second.as_ref().unwrap()),
            ["0%", "10%", "20%", "30%", "40%", "50%"]
        );
    }

    #[test]
    fn labels_are_exact() {
        let cases: [(f64, f64, &[&str]); 4] = [
            (0.0, 12.0, &["0.0", "2.5", "5.0", "7.5", "10.0", "12.5"]),
            (0.0, 1.2, &["0.00", "0.25", "0.50", "0.75", "1.00", "1.25"]),
            (0.0, 5e6, &["0", "1M", "2M", "3M", "4M", "5M"]),
            (
                1_000_000.0,
                1_000_004.0,
                &["1,000,000", "1,000,001", "1,000,002", "1,000,003", "1,000,004"],
            ),
        ];
        for (low, high, expected) in cases {
            let axis = Axis::new(low, high, false)
                .with_labels(|value, step| value_label(value, step, false, "General", false));
            assert_eq!(labels(&axis), expected);
        }

        assert_eq!(value_label(0.125, 0.125, true, "General", false), "12.5%");
        assert_eq!(value_label(0.0, 1.0, false, "yyyy-mm-dd", false), "1900-01-00");
        assert_eq!(value_label(0.0, 1.0, false, "yyyy-mm-dd", true), "1904-01-01");
    }

    #[test]
    fn values_are_stacked() {
        let list = vec![
            series(&[Some(1.0), Some(-1.0)]),
            series(&[None, Some(3.0)]),
            series(&[Some(3.0), Some(-4.0)]),
        ];
        let stacked = view(vec![plot(ChartKind::Column, Grouping::Stacked, list.clone())]);
        assert_eq!(ends(&stacked.spots[0][0]), [(0.0, 1.0), (0.0, -1.0)]);
        assert_eq!(ends(&stacked.spots[0][1]), [(0.0, 3.0)]);
        assert_eq!(ends(&stacked.spots[0][2]), [(1.0, 4.0), (-1.0, -5.0)]);

        let percent = view(vec![plot(ChartKind::Column, Grouping::PercentStacked, list)]);
        assert_eq!(ends(&percent.spots[0][2]), [(0.25, 1.0), (-0.125, -0.625)]);
    }

    /// Adding up all the series below each point again would take minutes here.
    #[test]
    fn many_stacked_series_are_fast() {
        let list = vec![series(&vec![Some(1.0); 300]); 6000];
        let started = std::time::Instant::now();
        let view = view(vec![plot(ChartKind::Column, Grouping::PercentStacked, list)]);
        assert_eq!(view.spots[0][5999][0].to, 1.0);
        assert!(started.elapsed().as_secs() < 10);
    }
}
