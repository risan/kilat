//! Reads the charts of a sheet: anchors from the drawing part, the rest from the chart parts.

use super::color::Theme;
use super::numfmt::clamp_code;
use super::package::Relations;
use super::sheet::{
    Anchor, CellRange, Chart, ChartEnd, ChartKind, Grouping, LegendPos, MAX_COLS, MAX_ROWS, Plot, Series,
    SheetEvent, Value, Workbook,
};
use super::xlsx::{Book, parse_range};
use super::xml::Node;
use std::collections::{BTreeMap, HashMap, HashSet};

const EMU_PER_PIXEL: f64 = 9525.0;
/// Chart parts that are read for a sheet, also those that give nothing.
const MAX_CHARTS: usize = 500;
/// Excel allows 255 series in a chart.
const MAX_SERIES: usize = 255;
/// A chart combines a few, such as columns with a line.
const MAX_PLOTS: usize = 16;
/// Over all charts of a sheet; a count in the file is not to be trusted.
const MAX_POINTS: usize = 2_000_000;
/// Cell ranges to look up, over all charts of a sheet.
const MAX_LOOKUPS: usize = 10_000;
/// Rows and cells to visit for them, over all charts of a sheet, so that a hostile file cannot keep
/// a thread busy for ever.
const MAX_VISITS: usize = 50_000_000;
/// Bytes of one label, and of all labels of a sheet. The same cell can be the label of many points.
const MAX_LABEL: usize = 1000;
const MAX_LABELS: usize = 16 << 20;

/// Where a value from a cell belongs.
#[derive(Clone, Copy)]
enum Slot {
    Title,
    XTitle,
    YTitle,
    Name(usize, usize),
    Categories(usize, usize),
    X(usize, usize),
    Values(usize, usize),
}

/// A cell range without cached values.
struct Lookup {
    chart: usize,
    slot: Slot,
    range: CellRange,
    /// Points that earlier ranges of the same list take.
    offset: usize,
}

struct ChartReader<'a> {
    book: &'a Book,
    workbook: &'a Workbook,
    charts: Vec<Chart>,
    charts_left: usize,
    /// The chart parts that were read, by their number in the file.
    parts: HashSet<usize>,
    /// The number of each sheet, by its name in small letters.
    sheets: HashMap<String, usize>,
    /// By sheet, so that each sheet is read only once.
    lookups: BTreeMap<usize, Vec<Lookup>>,
    lookups_left: usize,
    points_left: usize,
    visits_left: usize,
    label_bytes_left: usize,
}

pub fn read(book: &Book, workbook: &Workbook, drawing: &str) -> Vec<Chart> {
    let sheets = workbook.sheets().iter().enumerate();
    let mut reader = ChartReader {
        book,
        workbook,
        charts: Vec::new(),
        charts_left: MAX_CHARTS,
        parts: HashSet::new(),
        sheets: sheets
            .map(|(index, sheet)| (sheet.name.to_lowercase(), index))
            .collect(),
        lookups: BTreeMap::new(),
        lookups_left: MAX_LOOKUPS,
        points_left: MAX_POINTS,
        visits_left: MAX_VISITS,
        label_bytes_left: MAX_LABELS,
    };

    let tree = book.package.tree(drawing);
    match tree.as_ref().ok().and_then(|tree| tree.root()) {
        Some(root) => {
            let relations = book.package.relations(drawing);
            for anchor in root.children() {
                reader.read_anchor(anchor, &relations);
            }
        }
        None => book.package.mark_incomplete(),
    }

    reader.look_up_cells();
    for chart in &mut reader.charts {
        finish(chart, &book.theme);
    }

    reader.charts
}

impl ChartReader<'_> {
    fn read_anchor(&mut self, anchor: Node, relations: &Relations) {
        let corner = |name: &str| {
            let corner = anchor.child(name)?;
            let number = |name: &str| corner.child(name)?.text().trim().parse::<f64>().ok();
            Some(Anchor {
                col: number("col")?.clamp(0.0, f64::from(MAX_COLS - 1)) as u16,
                row: number("row")?.clamp(0.0, f64::from(MAX_ROWS - 1)) as u32,
                dx: pixels(number("colOff")),
                dy: pixels(number("rowOff")),
            })
        };
        let size = || {
            let size = anchor.child("ext")?;
            Some(ChartEnd::Size(
                pixels(size.number("cx")),
                pixels(size.number("cy")),
            ))
        };
        let place = match anchor.name() {
            "twoCellAnchor" => corner("from").zip(corner("to").map(ChartEnd::Cell)),
            "oneCellAnchor" => corner("from").zip(size()),
            "absoluteAnchor" => {
                let position = anchor.child("pos");
                let offset = |name: &str| pixels(position.and_then(|position| position.number(name)));
                Some(Anchor {
                    dx: offset("x"),
                    dy: offset("y"),
                    ..Anchor::default()
                })
                .zip(size())
            }
            _ => None,
        };
        let Some((from, to)) = place else {
            if anchor.descendants().any(|node| node.name() == "chart") {
                self.book.package.mark_incomplete();
            }

            return;
        };

        for reference in anchor.descendants().filter(|node| node.name() == "chart") {
            let Some(left) = self.charts_left.checked_sub(1) else {
                self.book.package.mark_incomplete();
                return;
            };

            self.charts_left = left;
            let relation = reference.attr("id").and_then(|id| relations.get(id));
            let package = &self.book.package;
            // Excel gives each chart a part of its own, so a second use of one only costs time.
            let tree = relation
                .filter(|relation| {
                    let number = package.index(&relation.target);
                    number.is_some_and(|number| self.parts.insert(number))
                })
                .and_then(|relation| package.tree(&relation.target).ok());
            match tree.as_ref().and_then(|tree| tree.root()?.child("chart")) {
                Some(chart) => self.read_chart(chart, from, to),
                None => package.mark_incomplete(),
            }
        }
    }

    fn read_chart(&mut self, node: Node, from: Anchor, to: ChartEnd) {
        let Some(area) = node.child("plotArea") else {
            self.book.package.mark_incomplete();
            return;
        };

        let index = self.charts.len();
        self.charts.push(Chart {
            from,
            to,
            title: String::new(),
            x_title: String::new(),
            y_title: String::new(),
            legend: node
                .child("legend")
                .map(|legend| match legend.child_val("legendPos") {
                    Some("t") => LegendPos::Top,
                    Some("b") => LegendPos::Bottom,
                    Some("l") => LegendPos::Left,
                    _ => LegendPos::Right,
                }),
            value_format: String::new(),
            second_format: String::new(),
            date1904: self.workbook.date1904,
            plots: Vec::new(),
            unsupported: None,
        });

        let axes: Vec<Node> = area
            .children()
            .filter(|node| node.name().ends_with("Ax"))
            .collect();
        let mut axis_ids = HashMap::new();
        for axis in &axes {
            if let Some(id) = axis.child_val("axId") {
                axis_ids.entry(id).or_insert(*axis);
            }
        }

        let mut plots: Vec<(Node, ChartKind)> = Vec::new();
        for node in area.children() {
            match kind_of(node) {
                Some(kind) if plots.len() < MAX_PLOTS => plots.push((node, kind)),
                Some(_) => self.book.package.mark_incomplete(),
                None => {
                    let chart = &mut self.charts[index];
                    chart.unsupported = chart.unsupported.or(unsupported(node.name()));
                }
            }
        }

        // The newer kinds, such as a waterfall, have no element for their plot here.
        if plots.is_empty() {
            self.charts[index].unsupported.get_or_insert(UNSUPPORTED);
        }

        // The second axis id of a plot is that of its values.
        let value_axis = |plot: Node| {
            let id = plot
                .children()
                .filter(|node| node.name() == "axId")
                .nth(1)?
                .val()?;
            axis_ids.get(id).copied()
        };
        let crosses_at_end = |axis: Node| axis.child_val("crosses") == Some("max");
        let any_at_end = plots
            .iter()
            .filter_map(|(plot, _)| value_axis(*plot))
            .any(crosses_at_end);
        let first_id = plots
            .first()
            .and_then(|(plot, _)| value_axis(*plot))
            .and_then(|axis| axis.child_val("axId"));

        let mut main_axis = None;
        let mut second_axis = None;
        for (plot, kind) in &plots {
            let axis = value_axis(*plot);
            let secondary_axis = axis.is_some_and(|axis| match any_at_end {
                true => crosses_at_end(axis),
                false => axis.child_val("axId") != first_id,
            });
            let place = if secondary_axis {
                &mut second_axis
            } else {
                &mut main_axis
            };
            *place = place.or(axis);

            self.read_plot(*plot, *kind, secondary_axis);
        }

        let chart = &self.charts[index];
        if chart.unsupported.is_none() && chart.plots.iter().all(|plot| plot.series.is_empty()) {
            self.charts.pop();
            self.lookups
                .values_mut()
                .for_each(|lookups| lookups.retain(|lookup| lookup.chart != index));
            return;
        }

        let chart = &mut self.charts[index];
        read_axis_format(main_axis, &mut chart.value_format);
        read_axis_format(second_axis, &mut chart.second_format);

        let is_scatter = plots.first().is_some_and(|(_, kind)| *kind == ChartKind::Scatter);
        let is_bar = plots.first().is_some_and(|(_, kind)| *kind == ChartKind::Bar);
        let values = main_axis.and_then(|axis| axis.child("title"));
        let main_id = main_axis.and_then(|axis| axis.child_val("axId"));
        let categories = axes
            .iter()
            .filter(|axis| match is_scatter {
                true => axis.child_val("axId") != main_id,
                false => axis.name() != "valAx",
            })
            .find_map(|axis| axis.child("title"));
        // The titles go by their place on the screen: horizontal bars have the values below.
        let (x_title, y_title) = if is_bar {
            (values, categories)
        } else {
            (categories, values)
        };
        self.read_title(x_title, Slot::XTitle);
        self.read_title(y_title, Slot::YTitle);
        self.read_title(node.child("title"), Slot::Title);

        // Excel names a chart with one series after that series, unless told not to.
        if node
            .child("title")
            .is_none_or(|title| title.child("tx").is_none())
            && !node.flag("autoTitleDeleted").unwrap_or(false)
        {
            let chart = &self.charts[index];
            let mut series = chart
                .plots
                .iter()
                .enumerate()
                .filter(|(_, plot)| !plot.series.is_empty());
            if let (Some((plot, found)), None) = (series.next(), series.next())
                && found.series.len() == 1
            {
                self.copy_name_to_title(plot);
            }
        }
    }

    fn copy_name_to_title(&mut self, plot: usize) {
        let index = self.charts.len() - 1;
        self.charts[index].title = self.charts[index].plots[plot].series[0].name.clone();
        for lookups in self.lookups.values_mut() {
            let name = lookups.iter().find(|lookup| {
                lookup.chart == index && matches!(lookup.slot, Slot::Name(at, 0) if at == plot)
            });
            if let Some(range) = name.map(|lookup| lookup.range) {
                lookups.push(Lookup {
                    chart: index,
                    slot: Slot::Title,
                    range,
                    offset: 0,
                });
            }
        }
    }

    fn read_title(&mut self, title: Option<Node>, slot: Slot) {
        let Some(source) = title.and_then(|title| title.child("tx")) else {
            return;
        };

        if let Some(rich) = source.child("rich") {
            let lines: Vec<String> = rich
                .children()
                .filter(|node| node.name() == "p")
                .map(|line| {
                    line.descendants()
                        .filter(|node| node.name() == "t")
                        .map(Node::text)
                        .collect()
                })
                .collect();
            self.set_text(slot, 0, lines.join("\n"));
        } else {
            self.read_points(source, slot);
        }
    }

    fn read_plot(&mut self, node: Node, kind: ChartKind, secondary_axis: bool) {
        let chart = self.charts.len() - 1;
        let plot = self.charts[chart].plots.len();
        self.charts[chart].plots.push(Plot {
            kind,
            grouping: match node.child_val("grouping") {
                Some("stacked") => Grouping::Stacked,
                Some("percentStacked") => Grouping::PercentStacked,
                _ => Grouping::Clustered,
            },
            secondary_axis,
            series: Vec::new(),
        });

        let theme = &self.book.theme;
        let mut order = Vec::new();
        let taken: usize = self.charts[chart]
            .plots
            .iter()
            .map(|plot| plot.series.len())
            .sum();
        for (index, node) in node.children().filter(|node| node.name() == "ser").enumerate() {
            if taken + index >= MAX_SERIES {
                self.book.package.mark_incomplete();
                break;
            }

            order.push(
                node.child("order")
                    .and_then(|order| order.number::<u32>("val"))
                    .unwrap_or(u32::MAX),
            );
            // The index chooses the default colour, also in a chart with more than one plot.
            let color_index = node
                .child("idx")
                .and_then(|node| node.number("val"))
                .unwrap_or(index);
            let color = shape_color(node, kind, theme);
            let point_colors = node
                .children()
                .filter(|node| node.name() == "dPt")
                .filter_map(|point| {
                    let index = point.child("idx")?.number("val")?;
                    Some((index, shape_color(point, kind, theme)?))
                });
            let point_colors = point_colors.take_while(|_| self.charge(1)).collect();
            let is_round = matches!(kind, ChartKind::Pie | ChartKind::Doughnut);
            self.charts[chart].plots[plot].series.push(Series {
                color: color.or_else(|| (!is_round).then(|| theme.accent(color_index))),
                point_colors,
                numbered: true,
                ..Series::default()
            });

            let sources = [
                ("tx", Slot::Name(plot, index)),
                ("cat", Slot::Categories(plot, index)),
                ("xVal", Slot::X(plot, index)),
                ("val", Slot::Values(plot, index)),
                ("yVal", Slot::Values(plot, index)),
            ];
            for (name, slot) in sources {
                if let Some(source) = node.child(name) {
                    // Numbers, unlike texts, say where each point is.
                    let numbers = source
                        .children()
                        .any(|reference| matches!(reference.name(), "numRef" | "numLit"));
                    if name == "xVal" && numbers {
                        self.charts[chart].plots[plot].series[index].numbered = false;
                    }

                    self.read_points(source, slot);
                }
            }
        }

        // Lookups refer to the series by position, so they move along.
        if !order.is_sorted() {
            self.sort_series(chart, plot, &order);
        }
    }

    fn sort_series(&mut self, chart: usize, plot: usize, order: &[u32]) {
        let mut sorted: Vec<usize> = (0..order.len()).collect();
        sorted.sort_by_key(|index| order[*index]);
        let series = &mut self.charts[chart].plots[plot].series;
        *series = sorted
            .iter()
            .map(|index| std::mem::take(&mut series[*index]))
            .collect();
        let mut moved = vec![0; order.len()];
        for (new, old) in sorted.iter().enumerate() {
            moved[*old] = new;
        }

        for lookup in self
            .lookups
            .values_mut()
            .flatten()
            .filter(|lookup| lookup.chart == chart)
        {
            match &mut lookup.slot {
                Slot::Name(at, series)
                | Slot::Categories(at, series)
                | Slot::X(at, series)
                | Slot::Values(at, series)
                    if *at == plot =>
                {
                    *series = moved[*series];
                }
                _ => {}
            }
        }
    }

    /// Reads cached or literal values, or else notes the cells to read them from.
    fn read_points(&mut self, source: Node, slot: Slot) {
        // <c:tx><c:v>name</c:v></c:tx>
        if let Some(text) = source.child("v") {
            self.set_text(slot, 0, text.text().to_string());
            return;
        }

        let Some(reference) = source.children().next() else {
            return;
        };

        let cache = match reference.name() {
            "numLit" | "strLit" => Some(reference),
            // The first level of a list with groups holds the names of the points themselves.
            "multiLvlStrRef" => reference
                .child("multiLvlStrCache")
                .and_then(|cache| cache.child("lvl")),
            _ => reference
                .child("numCache")
                .or_else(|| reference.child("strCache")),
        };
        if let Some(cache) = cache
            && cache.child("pt").is_some()
        {
            self.read_cache(cache, slot);
            return;
        }

        if let Some(formula) = reference.child("f") {
            self.add_lookups(formula.text(), slot);
        }
    }

    fn read_cache(&mut self, cache: Node, slot: Slot) {
        let code = cache.child("formatCode").map(Node::text);
        if let (Slot::Values(plot, _), Some(code)) = (slot, code) {
            self.set_value_format(self.charts.len() - 1, plot, code);
        }

        for point in cache.children().filter(|node| node.name() == "pt") {
            let Some((index, value)) = point.number::<usize>("idx").zip(point.child("v")) else {
                continue;
            };

            let text = value.text();
            match slot {
                Slot::X(..) | Slot::Values(..) => {
                    if let Ok(number) = text.trim().parse::<f64>() {
                        self.set_number(self.charts.len() - 1, slot, index, number);
                    }
                }
                _ => {
                    let code = point
                        .attr("formatCode")
                        .or(code)
                        .filter(|code| *code != "General");
                    let text = match (code, text.trim().parse::<f64>()) {
                        (Some(code), Ok(number)) => {
                            super::sheet::format_number(number, code, self.workbook.date1904)
                        }
                        _ => text.to_string(),
                    };
                    self.set_text(slot, index, text);
                }
            }
        }

        // Empty cells at the end have no point, but they do take room.
        let count = cache
            .child("ptCount")
            .and_then(|count| count.number::<usize>("val"))
            .unwrap_or(0);
        self.pad(self.charts.len() - 1, slot, count);
    }

    fn add_lookups(&mut self, formula: &str, slot: Slot) {
        let formula = formula.trim();
        let formula = formula
            .strip_prefix('(')
            .and_then(|rest| rest.strip_suffix(')'))
            .unwrap_or(formula);
        let mut offset = 0;
        let mut quoted = false;
        let parts = formula.split(|char| {
            quoted ^= char == '\'';
            char == ',' && !quoted
        });
        for part in parts {
            // Every try counts, also one that finds nothing.
            let Some(left) = self.lookups_left.checked_sub(1) else {
                self.book.package.mark_incomplete();
                return;
            };

            self.lookups_left = left;
            let Some((sheet, cells)) = part.rsplit_once('!') else {
                self.book.package.mark_incomplete();
                continue;
            };

            let name = sheet.trim();
            let name = name
                .strip_prefix('\'')
                .and_then(|name| name.strip_suffix('\''))
                .unwrap_or(name);
            let name = name.replace("''", "'").to_lowercase();
            let sheet = self.sheets.get(&name).copied();
            let (Some(sheet), Some(range)) = (sheet, parse_range(cells)) else {
                self.book.package.mark_incomplete();
                continue;
            };

            let chart = self.charts.len() - 1;
            self.lookups.entry(sheet).or_default().push(Lookup {
                chart,
                slot,
                range,
                offset,
            });
            offset += size_of(range);
        }
    }

    fn look_up_cells(&mut self) {
        // Many sheets can name one part, which is read once for all of them.
        let mut parts: BTreeMap<Option<usize>, (usize, Vec<Lookup>)> = BTreeMap::new();
        for (sheet, lookups) in std::mem::take(&mut self.lookups) {
            let part = self.book.part(sheet);
            let number = part.and_then(|part| self.book.package.index(part));
            let (_, all) = parts.entry(number).or_insert((sheet, Vec::new()));
            all.extend(lookups);
        }

        for (sheet, lookups) in parts.into_values() {
            let last_row = lookups
                .iter()
                .map(|lookup| lookup.range.last_row)
                .max()
                .unwrap_or(0);
            let (book, workbook) = (self.book, self.workbook);
            let mut sink = |event| {
                let SheetEvent::Rows(block) = event else {
                    return true;
                };

                let (first, last) = block.rows();
                for lookup in &lookups {
                    let range = lookup.range;
                    for row in first.max(range.first_row)..=last.min(range.last_row) {
                        let width = usize::from(range.last_col - range.first_col) + 1;
                        let start = (row - range.first_row) as usize * width + lookup.offset;
                        let mut visits = 1;
                        let cols = (range.first_col, range.last_col);
                        workbook.for_each_cell_between(&block, row, cols, &mut |col, cell| {
                            visits += 1;
                            self.set_cell(lookup, start + usize::from(col - range.first_col), &cell);
                        });
                        self.visits_left = self.visits_left.saturating_sub(visits);
                        if self.visits_left == 0 {
                            return false;
                        }
                    }
                }

                last < last_row
            };

            // A sheet that cannot be read leaves gaps in the chart.
            if book.stream_rows(workbook, sheet, &mut sink).is_err() || self.visits_left == 0 {
                book.package.mark_incomplete();
            }

            for lookup in &lookups {
                if lookup.range.last_row < MAX_ROWS - 1 && lookup.range.last_col < MAX_COLS as u16 - 1 {
                    self.pad(lookup.chart, lookup.slot, lookup.offset + size_of(lookup.range));
                }
            }
        }
    }

    fn set_cell(&mut self, lookup: &Lookup, index: usize, cell: &super::sheet::Cell) {
        match (lookup.slot, cell.value) {
            (_, Value::Empty) => {}
            (Slot::X(..) | Slot::Values(..), Value::Number(number)) => {
                if let Slot::Values(plot, _) = lookup.slot {
                    let workbook = self.workbook;
                    self.set_value_format(lookup.chart, plot, &workbook.styles.format(cell.style).code);
                }

                self.set_number(lookup.chart, lookup.slot, index, number);
            }
            (Slot::X(plot, series), Value::Text(_)) => {
                self.charts[lookup.chart].plots[plot].series[series].numbered = true;
            }
            (Slot::X(..) | Slot::Values(..), _) => {}
            _ if self.label_bytes_left == 0 => {}
            _ => {
                let text = self.workbook.format(cell);
                // A long text takes a while to write, even when nothing of it is kept.
                self.visits_left = self.visits_left.saturating_sub(text.len() / 64);
                self.set_text_of(lookup.chart, lookup.slot, index, text.trim().to_string());
            }
        }
    }

    /// The axis takes the number format of the first value, unless it has its own.
    fn set_value_format(&mut self, chart: usize, plot: usize, code: &str) {
        let chart = &mut self.charts[chart];
        let format = if chart.plots[plot].secondary_axis {
            &mut chart.second_format
        } else {
            &mut chart.value_format
        };
        if format.is_empty() {
            *format = clamp_code(code).to_string();
        }
    }

    fn set_text(&mut self, slot: Slot, index: usize, text: String) {
        self.set_text_of(self.charts.len() - 1, slot, index, text);
    }

    fn set_text_of(&mut self, chart: usize, slot: Slot, index: usize, text: String) {
        let mut text = text;
        let length = text.len();
        text.truncate(text.floor_char_boundary(MAX_LABEL.min(self.label_bytes_left)));
        text.shrink_to_fit();
        self.label_bytes_left -= text.len();
        if text.len() < length {
            self.book.package.mark_incomplete();
        }

        let place = match slot {
            Slot::Title => &mut self.charts[chart].title,
            Slot::XTitle => &mut self.charts[chart].x_title,
            Slot::YTitle => &mut self.charts[chart].y_title,
            Slot::Name(plot, series) => &mut self.charts[chart].plots[plot].series[series].name,
            _ => {
                self.pad(chart, slot, index.saturating_add(1));
                let Some(place) = self.categories(chart, slot).and_then(|list| list.get_mut(index)) else {
                    return;
                };

                *place = text;
                return;
            }
        };

        // A name can span some cells.
        if !place.is_empty() && !text.is_empty() {
            place.push(' ');
        }

        place.push_str(&text);
    }

    fn set_number(&mut self, chart: usize, slot: Slot, index: usize, number: f64) {
        self.pad(chart, slot, index.saturating_add(1));
        if let Some(place) = self.numbers(chart, slot).and_then(|list| list.get_mut(index)) {
            *place = Some(number);
        }
    }

    fn numbers(&mut self, chart: usize, slot: Slot) -> Option<&mut Vec<Option<f64>>> {
        let plots = &mut self.charts[chart].plots;
        match slot {
            Slot::X(plot, series) => Some(&mut plots[plot].series[series].x),
            Slot::Values(plot, series) => Some(&mut plots[plot].series[series].values),
            _ => None,
        }
    }

    fn categories(&mut self, chart: usize, slot: Slot) -> Option<&mut Vec<String>> {
        match slot {
            Slot::Categories(plot, series) => {
                Some(&mut self.charts[chart].plots[plot].series[series].categories)
            }
            _ => None,
        }
    }

    /// Takes points from the budget of the sheet, and says whether there were enough.
    fn charge(&mut self, points: usize) -> bool {
        let Some(left) = self.points_left.checked_sub(points) else {
            self.book.package.mark_incomplete();
            return false;
        };

        self.points_left = left;
        true
    }

    /// Makes a list at least `len` long, as far as the budget goes.
    fn pad(&mut self, chart: usize, slot: Slot, len: usize) {
        let now = self.numbers(chart, slot).map(|list| list.len());
        let now = now.or_else(|| self.categories(chart, slot).map(|list| list.len()));
        let Some(more) = now.and_then(|now| len.checked_sub(now)) else {
            return;
        };

        if !self.charge(more) {
            return;
        }

        if let Some(list) = self.numbers(chart, slot) {
            list.resize(len, None);
        } else if let Some(list) = self.categories(chart, slot) {
            list.resize(len, String::new());
        }
    }
}

/// Settings that need the values.
fn finish(chart: &mut Chart, theme: &Theme) {
    // A second axis alone is the main one.
    if chart.plots.iter().all(|plot| plot.secondary_axis) {
        chart
            .plots
            .iter_mut()
            .for_each(|plot| plot.secondary_axis = false);
        chart.value_format = std::mem::take(&mut chart.second_format);
    }

    for format in [&mut chart.value_format, &mut chart.second_format] {
        if format.is_empty() {
            *format = "General".to_string();
        }
    }

    let series = chart.plots.iter_mut().flat_map(|plot| &mut plot.series);
    for (index, series) in series.enumerate().filter(|(_, series)| series.name.is_empty()) {
        series.name = format!("Series{}", index + 1);
    }

    for plot in chart
        .plots
        .iter_mut()
        .filter(|plot| matches!(plot.kind, ChartKind::Pie | ChartKind::Doughnut))
    {
        for series in plot.series.iter_mut().filter(|series| series.color.is_none()) {
            let mut colors = BTreeMap::new();
            // More slices than this cannot be told apart anyway.
            for index in 0..series.values.len().min(256) {
                colors.insert(index as u32, theme.accent(index));
            }

            colors.extend(series.point_colors.drain(..));
            series.point_colors = colors.into_iter().collect();
        }
    }
}

/// The format of an axis, which can be linked to the one of its values.
fn read_axis_format(axis: Option<Node>, format: &mut String) {
    let Some(own) = axis.and_then(|axis| axis.child("numFmt")) else {
        return;
    };

    let linked = matches!(own.attr("sourceLinked"), Some("1" | "true"));
    if let Some(code) = own.attr("formatCode")
        && (!linked || format.is_empty())
    {
        *format = clamp_code(code).to_string();
    }
}

fn size_of(range: CellRange) -> usize {
    (range.last_row - range.first_row + 1) as usize * (usize::from(range.last_col - range.first_col) + 1)
}

fn pixels(emu: Option<f64>) -> f32 {
    (emu.unwrap_or(0.0) / EMU_PER_PIXEL).clamp(-100_000.0, 100_000.0) as f32
}

fn kind_of(plot: Node) -> Option<ChartKind> {
    Some(match plot.name() {
        "barChart" | "bar3DChart" if plot.child_val("barDir") == Some("bar") => ChartKind::Bar,
        "barChart" | "bar3DChart" => ChartKind::Column,
        "lineChart" | "line3DChart" => ChartKind::Line,
        "areaChart" | "area3DChart" => ChartKind::Area,
        "pieChart" | "pie3DChart" | "ofPieChart" => ChartKind::Pie,
        "doughnutChart" => ChartKind::Doughnut,
        "scatterChart" => ChartKind::Scatter,
        _ => return None,
    })
}

const UNSUPPORTED: &str = "This kind of chart is not shown";

/// What to say about a plot that `kind_of` does not know. Another geometry, such as lines for the
/// spokes of a radar, would read as other data.
fn unsupported(plot: &str) -> Option<&'static str> {
    Some(match plot {
        "bubbleChart" => "Bubble charts are not shown",
        "radarChart" => "Radar charts are not shown",
        "stockChart" => "Stock charts are not shown",
        "surfaceChart" | "surface3DChart" => "Surface charts are not shown",
        name if name.ends_with("Chart") => UNSUPPORTED,
        _ => return None,
    })
}

/// The colour of a series or a point. Lines have it in the outline or else in the markers, the other
/// kinds in the fill.
fn shape_color(node: Node, kind: ChartKind, theme: &Theme) -> Option<u32> {
    let shape = node.child("spPr");
    if !matches!(kind, ChartKind::Line | ChartKind::Scatter) {
        return theme.fill_color(shape?);
    }

    let line = shape.and_then(|shape| theme.fill_color(shape.child("ln")?));
    line.or_else(|| theme.fill_color(node.child("marker")?.child("spPr")?))
}
