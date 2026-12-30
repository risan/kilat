use calamine::{Data, Reader};
use kilat_core::office::sheet::*;
use std::io::Write;
use std::path::PathBuf;

#[path = "fixtures/office/damage.rs"]
mod damage;
#[path = "fixtures/office/memory.rs"]
mod memory;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/office")
        .join(name)
}

#[derive(Default)]
struct Sheet {
    layout: Layout,
    blocks: Vec<RowBlock>,
    merges: Vec<CellRange>,
    hidden: Vec<u32>,
    charts: Vec<Chart>,
}

fn load(book: &Workbook, index: usize) -> Sheet {
    let mut sheet = Sheet::default();
    let mut layouts = 0;
    let result = book.load_sheet(index, &mut |event| {
        match event {
            SheetEvent::Layout(layout) => {
                assert!(sheet.blocks.is_empty(), "the layout comes first");
                layouts += 1;
                sheet.layout = layout;
            }
            SheetEvent::Rows(block) => sheet.blocks.push(block),
            SheetEvent::Merges(merges) => sheet.merges = merges,
            SheetEvent::HiddenRows(rows) => sheet.hidden.extend(rows),
            SheetEvent::Charts(charts) => sheet.charts = charts,
        }

        true
    });
    result.unwrap();
    assert_eq!(layouts, 1);

    sheet
}

fn cell<'a>(book: &'a Workbook, sheet: &'a Sheet, row: u32, col: u16) -> Option<Cell<'a>> {
    sheet.blocks.iter().find_map(|block| book.cell(block, row, col))
}

fn text(book: &Workbook, sheet: &Sheet, row: u32, col: u16) -> String {
    cell(book, sheet, row, col)
        .map(|cell| book.format(&cell))
        .unwrap_or_default()
}

fn style(book: &Workbook, sheet: &Sheet, row: u32, col: u16) -> CellStyle {
    *book.style(cell(book, sheet, row, col).unwrap().style)
}

#[test]
fn workbook_can_move_between_threads() {
    fn check<T: Send + Sync>() {}
    check::<Workbook>();
    check::<RowBlock>();
}

#[test]
fn xlsx_values_and_styles() {
    let book = Workbook::open(&fixture("styles.xlsx")).unwrap();
    let names: Vec<_> = book
        .sheets()
        .iter()
        .map(|sheet| (sheet.name.as_str(), sheet.hidden))
        .collect();
    assert_eq!(names, [("Styles", false), ("Hidden", true), ("Far", false)]);

    let sheet = load(&book, 0);
    let first = style(&book, &sheet, 0, 0);
    assert!(first.bold && first.italic && first.underline && first.strike);
    assert_eq!(first.color, Some(0xFF0000));
    assert_eq!(style(&book, &sheet, 0, 1).color, None);
    // Accent 1 of the theme (4F81BD), half as dark.
    assert_eq!(style(&book, &sheet, 0, 1).fill, Some(0xA7C0DE));
    assert_eq!(style(&book, &sheet, 0, 5).fill, Some(0xFFFF00));
    let centred = style(&book, &sheet, 0, 2);
    assert_eq!((centred.align, centred.wrap), (HAlign::Center, true));
    assert_eq!(cell(&book, &sheet, 0, 3).unwrap().value, Value::Empty);
    assert_eq!(style(&book, &sheet, 0, 3).borders, [true, false, false, true]);
    assert!(
        cell(&book, &sheet, 0, 4).is_none(),
        "an empty cell without a fill or border takes no memory"
    );

    let row: Vec<_> = (0..6).map(|col| text(&book, &sheet, 1, col)).collect();
    assert_eq!(
        row,
        [
            "1,234,567.89",
            "25.6%",
            "2024-02-29 1:30 PM",
            "TRUE",
            "#DIV/0!",
            "(42.50) €"
        ]
    );
    assert_eq!(cell(&book, &sheet, 1, 4).unwrap().value, Value::Error("#DIV/0!"));

    let mut seen = Vec::new();
    book.for_each_cell(&sheet.blocks[0], 0, &mut |col, _| seen.push(col));
    assert_eq!(seen, [0, 1, 2, 3, 5]);
    assert_eq!(text(&book, &load(&book, 2), 1_048_575, 16_383), "last");
}

#[test]
fn xlsx_layout() {
    let book = Workbook::open(&fixture("styles.xlsx")).unwrap();
    let sheet = load(&book, 0);
    let merged = CellRange {
        first_row: 4,
        first_col: 0,
        last_row: 5,
        last_col: 2,
    };
    assert_eq!(sheet.merges, [merged]);
    assert_eq!((sheet.layout.frozen_rows, sheet.layout.frozen_cols), (2, 1));
    assert!(sheet.layout.hide_gridlines);
    assert_eq!(
        (sheet.layout.default_width, sheet.layout.default_height),
        (64.0, 20.0)
    );
    assert_eq!(
        sheet.layout.columns[0],
        ColumnWidth {
            first: 0,
            last: 0,
            width: 140.0
        }
    );
    assert_eq!(
        sheet.layout.columns[1],
        ColumnWidth {
            first: 1,
            last: 1,
            width: 0.0
        }
    );
}

#[test]
fn xlsx_with_unusual_xml() {
    let book = Workbook::open(&fixture("by_hand.xlsx")).unwrap();
    assert_eq!(book.sheets()[0].name, "A & B");

    let sheet = load(&book, 0);
    let first: Vec<_> = (0..6).map(|col| text(&book, &sheet, 0, col)).collect();
    assert_eq!(
        first,
        ["Rich text", "linebreak_", "inline & more", "ab", "#N/A", "FALSE"]
    );
    let second: Vec<_> = (0..4).map(|col| text(&book, &sheet, 1, col)).collect();
    assert_eq!(second, ["1/1/1904", "29/2/2024", "", "#NUM!"]);
    assert_eq!(sheet.layout.default_width, 75.0);
    assert_eq!(sheet.layout.default_height, 24.0);
}

#[test]
fn chart_with_cached_values() {
    let book = Workbook::open(&fixture("by_hand.xlsx")).unwrap();
    let chart = load(&book, 0).charts.remove(0);
    assert_eq!(
        chart.from,
        Anchor {
            col: 0,
            row: 0,
            dx: 10.0,
            dy: 20.0
        }
    );
    assert_eq!(chart.to, ChartEnd::Size(500.0, 300.0));
    assert_eq!(chart.title, "Two runs");
    assert_eq!(chart.legend, Some(LegendPos::Top));
    assert_eq!(chart.value_format, "0.0");

    let plot = &chart.plots[0];
    assert_eq!((plot.kind, plot.grouping), (ChartKind::Column, Grouping::Stacked));
    // The file has them in the other order.
    assert_eq!(plot.series[0].name, "First");
    assert_eq!(plot.series[0].color, Some(0x00FF00));
    assert_eq!(plot.series[0].values, [Some(4.0), Some(5.0), None]);
    assert_eq!(plot.series[1].values, [Some(1.0), None, Some(3.0)]);
    assert_eq!(plot.series[1].categories, ["Jan", "Feb", ""]);
    // Accent 2 of the default theme (ED7D31) at half its brightness.
    assert_eq!(plot.series[1].color, Some(0x843C0B));
}

#[test]
fn charts_without_cached_values() {
    let book = Workbook::open(&fixture("charts.xlsx")).unwrap();
    let charts = load(&book, 1).charts;
    let kinds: Vec<_> = charts.iter().map(|chart| chart.plots[0].kind).collect();
    use ChartKind::*;
    assert_eq!(kinds, [Column, Bar, Pie, Doughnut, Scatter, Area, Column]);

    let column = &charts[0];
    assert_eq!(column.title, "Sales and costs");
    assert_eq!(
        (column.x_title.as_str(), column.y_title.as_str()),
        ("Month", "Money")
    );
    assert_eq!(
        column.from,
        Anchor {
            col: 1,
            row: 1,
            dx: 0.0,
            dy: 0.0
        }
    );
    let series = &column.plots[0].series;
    assert_eq!(
        (series[0].name.as_str(), series[1].name.as_str()),
        ("Sales", "Costs")
    );
    assert_eq!(series[0].values, [Some(10.0), Some(20.0), None, Some(40.0)]);
    assert_eq!(
        series[0].categories,
        ["Jan 2024", "Feb 2024", "Mar 2024", "Apr 2024"]
    );
    assert_eq!(
        (series[0].color, series[1].color),
        (Some(0x4F81BD), Some(0xC0504D))
    );

    let bar = &charts[1];
    assert_eq!(bar.plots[0].grouping, Grouping::PercentStacked);
    assert_eq!((bar.x_title.as_str(), bar.y_title.as_str()), ("Money", "Month"));
    assert_eq!(bar.legend, Some(LegendPos::Bottom));

    let pie = &charts[2];
    assert_eq!(pie.title, "Sales");
    assert_eq!(pie.plots[0].series[0].point_colors[1], (1, 0xC0504D));
    assert_eq!(pie.plots[0].series[0].categories[3], "Apr 2024");

    let scatter = &charts[4];
    assert_eq!(scatter.legend, None);
    assert_eq!(
        scatter.plots[0].series[0].x,
        [Some(10.0), Some(20.0), None, Some(40.0)]
    );
    assert_eq!(scatter.plots[0].series[0].values[3], Some(16.0));

    let combined = &charts[6];
    let plots: Vec<_> = combined
        .plots
        .iter()
        .map(|plot| (plot.kind, plot.secondary_axis))
        .collect();
    assert_eq!(plots, [(Column, false), (Line, true)]);
    assert_eq!(combined.plots[1].series[0].values[0], Some(0.1));
    assert_eq!(
        (combined.value_format.as_str(), combined.second_format.as_str()),
        ("#,##0", "0%")
    );
}

#[test]
fn xls_values_and_layout() {
    let book = Workbook::open(&fixture("book.xls")).unwrap();
    let names: Vec<_> = book
        .sheets()
        .iter()
        .map(|sheet| (sheet.name.as_str(), sheet.hidden))
        .collect();
    assert_eq!(names, [("Alles", false), ("Second", true)]);

    let sheet = load(&book, 0);
    let row: Vec<_> = (0..11).map(|col| text(&book, &sheet, 0, col)).collect();
    assert_eq!(row[..5], ["1,234.50", "2024-02-29", "TRUE", "ab", "2"]);
    assert_eq!(row[5..], ["0.1", "-7", "12.34", "1E+100", "", "#DIV/0!"]);
    assert_eq!(
        text(&book, &sheet, 152, 0),
        format!("149:{}", "é".repeat(97 + 149 % 7))
    );
    assert_eq!(text(&book, &sheet, 3, 0), format!("0:{}", "Ω".repeat(97)));

    let first = style(&book, &sheet, 0, 0);
    assert!(first.bold && first.italic && first.wrap);
    assert_eq!(
        (first.align, first.borders),
        (HAlign::Center, [true, false, false, true])
    );
    assert_eq!((first.color, first.fill), (Some(0xFF0000), Some(0x010203)));
    assert_eq!(style(&book, &sheet, 0, 1).color, None);

    assert_eq!(
        sheet.merges,
        [CellRange {
            first_row: 1,
            first_col: 0,
            last_row: 2,
            last_col: 1
        }]
    );
    assert_eq!((sheet.layout.frozen_rows, sheet.layout.frozen_cols), (1, 2));
    assert!(sheet.layout.hide_gridlines);
    let widths: Vec<_> = sheet.layout.columns.iter().map(|column| column.width).collect();
    assert_eq!(widths, [140.0, 0.0]);

    let second = load(&book, 1);
    assert_eq!(text(&book, &second, 4, 3), "second sheet");
    // These two are the wrong way round in the file.
    assert_eq!(
        (text(&book, &second, 6, 2), text(&book, &second, 6, 5)),
        ("222.25".into(), "111.25".into())
    );
}

/// Another reader has to find the same values in every cell.
#[test]
fn same_values_as_calamine() {
    for name in ["styles.xlsx", "charts.xlsx", "book.xls"] {
        let book = Workbook::open(&fixture(name)).unwrap();
        let mut other = calamine::open_workbook_auto(fixture(name)).unwrap();
        // The other reader makes room for all cells up to the last one.
        for (index, info) in book
            .sheets()
            .iter()
            .enumerate()
            .filter(|(_, info)| info.name != "Far")
        {
            let sheet = load(&book, index);
            let range = other.worksheet_range(&info.name).unwrap();
            let mut compared = 0;
            for (row, col, expected) in range.used_cells() {
                let (first_row, first_col) = range.start().unwrap();
                let (row, col) = (first_row + row as u32, first_col as u16 + col as u16);
                let value = cell(&book, &sheet, row, col).map(|cell| cell.value);
                let same = match (expected, value) {
                    (Data::Float(expected), Some(Value::Number(value))) => *expected == value,
                    (Data::Int(expected), Some(Value::Number(value))) => *expected as f64 == value,
                    (Data::DateTime(expected), Some(Value::Number(value))) => expected.as_f64() == value,
                    (Data::String(expected), Some(Value::Text(value))) => expected == value,
                    (Data::String(expected), None) => expected.is_empty(),
                    (Data::Bool(expected), Some(Value::Bool(value))) => *expected == value,
                    (Data::Error(expected), Some(Value::Error(value))) => expected.to_string() == value,
                    _ => false,
                };
                assert!(
                    same,
                    "{name} {} {row},{col}: {expected:?} and {value:?}",
                    info.name
                );
                compared += 1;
            }

            assert!(compared > 0);
        }
    }
}

#[test]
fn a_width_counts_only_for_its_own_columns() {
    let book = Workbook::open(&fixture("view.xlsx")).unwrap();
    let layout = load(&book, 0).layout;
    let widths = layout.widths();
    assert_eq!(widths.len(), 16_384);
    // E is hidden, and so is everything from H on.
    assert_eq!((widths[4], widths[7], widths[16_383]), (0.0, 0.0, 0.0));
    assert_eq!([widths[0], widths[5], widths[6]], [layout.default_width; 3]);
    assert!(layout.default_width > 8.0);
}

#[test]
fn a_whole_workbook_has_no_warning() {
    for name in ["styles.xlsx", "charts.xlsx", "view.xlsx", "book.xls"] {
        let book = Workbook::open(&fixture(name)).unwrap();
        (0..book.sheets().len()).for_each(|index| drop(load(&book, index)));
        assert_eq!(book.warning(), None, "{name}");
    }
}

#[test]
fn a_workbook_with_missing_parts_has_a_warning() {
    let strings = damage::with_part(&fixture("by_hand.xlsx"), "xl/sharedStrings.xml", |out| {
        out.push_str("<sst><si><t>only this</t></si><si><t>second</");
    });
    let checksum = damage::with_wrong_checksum(&fixture("by_hand.xlsx"), "break_x005F_", "braek_x005F_");
    for copy in [strings, checksum] {
        let book = Workbook::open(&copy).unwrap();
        let _ = std::fs::remove_file(copy);
        assert_eq!(book.warning(), Some("Part of this workbook could not be read."));
    }
}

#[test]
fn a_damaged_sheet_gives_its_rows_and_an_error() {
    let cut = damage::with_part(&fixture("by_hand.xlsx"), "xl/worksheets/sheet1.xml", |out| {
        out.push_str("<worksheet><sheetData><row><c><v>1234</v></c></row><row>");
    });
    let checksum = damage::with_wrong_checksum(&fixture("by_hand.xlsx"), "<x:v>5</x:v>", "<x:v>6</x:v>");
    for copy in [cut, checksum] {
        let book = Workbook::open(&copy).unwrap();
        let mut cells = 0;
        let result = book.load_sheet(0, &mut |event| {
            if let SheetEvent::Rows(block) = event {
                book.for_each_cell(&block, 0, &mut |_, _| cells += 1);
            }

            true
        });
        let _ = std::fs::remove_file(copy);
        assert!(result.is_err() && cells > 0);
    }
}

/// A copy of `by_hand.xlsx` with other parts, one after the other.
fn changed(parts: &[(&str, &str)]) -> PathBuf {
    let mut path = fixture("by_hand.xlsx");
    for (step, (part, content)) in parts.iter().enumerate() {
        let next = damage::with_part(&path, part, |out| out.push_str(content));
        if step > 0 {
            let _ = std::fs::remove_file(path);
        }

        path = next;
    }

    path
}

/// The first sheet of such a copy, and the warning after it was loaded.
fn load_changed(parts: &[(&str, &str)]) -> (Sheet, Option<&'static str>) {
    let copy = changed(parts);
    let book = Workbook::open(&copy).unwrap();
    let sheet = load(&book, 0);
    let _ = std::fs::remove_file(copy);

    (sheet, book.warning())
}

const WARNING: Option<&str> = Some("Part of this workbook could not be read.");

fn worksheet(data: &str) -> String {
    format!("<worksheet><sheetData>{data}</sheetData><drawing id='rId1'/></worksheet>")
}

fn chart_part(area: &str) -> String {
    format!("<chartSpace><chart><plotArea>{area}</plotArea></chart></chartSpace>")
}

/// The chart part of a sheet that has one, with these series.
fn with_series(sheet: &str, series: &str) -> Vec<Chart> {
    let chart = chart_part(&format!("<lineChart>{series}</lineChart>"));
    let parts = [
        ("xl/worksheets/sheet1.xml", worksheet(sheet)),
        ("xl/charts/c.xml", chart),
    ];

    load_changed(&parts.each_ref().map(|(part, content)| (*part, content.as_str())))
        .0
        .charts
}

/// The charts of a sheet with one chart part that has this plot area.
fn with_area(area: &str) -> (Vec<Chart>, Option<&'static str>) {
    let (sheet, warning) = load_changed(&[("xl/charts/c.xml", &chart_part(area))]);

    (sheet.charts, warning)
}

/// A drawing with a chart for each of these relationship ids.
fn drawing(ids: &[&str]) -> String {
    let anchors = ids
        .iter()
        .map(|id| format!("<absoluteAnchor><ext cx='9525' cy='9525'/><chart id='{id}'/></absoluteAnchor>"));

    format!("<wsDr>{}</wsDr>", anchors.collect::<String>())
}

const POINT: &str = "<ser><val><numLit><pt idx='0'><v>1</v></pt></numLit></val></ser>";

/// Looking at every cell of the rows for each series would take minutes here.
#[test]
fn chart_values_in_wide_rows_are_found_fast() {
    let row = format!("<row>{}</row>", "<c><v>7</v></c>".repeat(16_384));
    let ranges = vec!["'A &amp; B'!$C$1:$C$40"; 9000].join(",");
    let series = format!("<ser><val><numRef><f>({ranges})</f></numRef></val></ser>");
    let started = std::time::Instant::now();
    let charts = with_series(&row.repeat(40), &series);
    let values = &charts[0].plots[0].series[0].values;
    assert_eq!((values.len(), values.last()), (360_000, Some(&Some(7.0))));
    assert!(started.elapsed().as_secs() < 15, "{:?}", started.elapsed());
}

#[test]
fn labels_of_a_chart_have_a_limit() {
    let sheet = format!("<row><c t='str'><v>{}</v></c></row>", "long ".repeat(6000));
    let series = "<ser><cat><strRef><f>'A &amp; B'!$A$1:$A$10</f></strRef></cat>\
                  <val><numLit><pt idx='0'><v>1</v></pt></numLit></val></ser>";
    let charts = with_series(&sheet.repeat(10), &series.repeat(5000));
    let labels = charts[0].plots[0]
        .series
        .iter()
        .flat_map(|series| &series.categories);
    assert!(charts[0].plots[0].series[0].categories[0].starts_with("long long"));
    assert!(labels.map(String::len).sum::<usize>() <= 16 << 20);
}

#[test]
fn a_number_format_does_not_repeat_text_for_ever() {
    let copy = damage::with_part(&fixture("by_hand.xlsx"), "xl/styles.xml", |out| {
        out.push_str(&format!(
            "<styleSheet><numFmts><numFmt numFmtId='164' formatCode='{}'/></numFmts>\
             <cellXfs><xf numFmtId='164'/></cellXfs></styleSheet>",
            "@".repeat(1000)
        ));
    });
    let sheet = damage::with_part(&copy, "xl/worksheets/sheet1.xml", |out| {
        let text = "x".repeat(100_000);
        out.push_str(&format!(
            "<worksheet><sheetData><row><c s='0' t='str'><v>{text}</v></c></row></sheetData></worksheet>"
        ));
    });
    let book = Workbook::open(&sheet).unwrap();
    assert_eq!(text(&book, &load(&book, 0), 0, 0).len(), 200_000);
    for copy in [copy, sheet] {
        let _ = std::fs::remove_file(copy);
    }
}

/// A stray end tag must not add the same text again, which takes memory without an end.
#[test]
fn stray_end_tags_do_not_repeat_shared_strings() {
    let strings = format!(
        "<sst><si><t>{}</t></si>{}</sst>",
        "x".repeat(100_000),
        "</si>".repeat(4000)
    );
    let sheet = "<worksheet><sheetData><row><c t='s'><v>0</v></c><c t='s'><v>5</v></c></row>\
                 </sheetData></worksheet>";
    let parts = [
        ("xl/sharedStrings.xml", strings.as_str()),
        ("xl/worksheets/sheet1.xml", sheet),
    ];
    let copy = changed(&parts);
    let (book, peak) = memory::peak_of(|| Workbook::open(&copy).unwrap());
    let _ = std::fs::remove_file(copy);
    assert!(peak < 50 << 20, "{peak}");

    let sheet = load(&book, 0);
    assert_eq!(text(&book, &sheet, 0, 0).len(), 100_000);
    assert_eq!(text(&book, &sheet, 0, 1), "");
    assert_eq!(book.warning(), WARNING);
}

#[test]
fn a_stray_end_tag_does_not_end_a_cell_again() {
    let sheet = "<worksheet><sheetData><row><c><v>1</v></c></c></row></sheetData></worksheet>";
    let (sheet, warning) = load_changed(&[("xl/worksheets/sheet1.xml", sheet)]);
    assert_eq!((sheet.blocks.len(), warning), (1, None));
}

#[test]
fn many_sheets_with_one_part_share_its_name() {
    let sheets: String = (0..5000)
        .map(|number| format!("<sheet name='s{number}' id='rId1'/>"))
        .collect();
    let relations = format!(
        "<Relationships><Relationship Id='rId1' Type='x/worksheet' Target='{}'/></Relationships>",
        "a".repeat(60_000)
    );
    let parts = [
        (
            "xl/workbook.xml",
            &*format!("<workbook><sheets>{sheets}</sheets></workbook>"),
        ),
        ("xl/_rels/workbook.xml.rels", &*relations),
    ];
    let copy = changed(&parts);
    let (book, peak) = memory::peak_of(|| Workbook::open(&copy).unwrap());
    let _ = std::fs::remove_file(copy);
    assert_eq!(book.sheets().len(), 5000);
    assert!(peak < 50 << 20, "{peak}");
}

/// Each target gets the folder of the workbook in front, so their number has a limit.
#[test]
fn the_relationships_of_a_part_have_a_limit() {
    let many: String = (0..2000)
        .map(|number| {
            format!(
                "<Relationship Id='x{number}' Type='x/other' Target='{}'/>",
                "a".repeat(20_000)
            )
        })
        .collect();
    let relations = format!(
        "<Relationships><Relationship Id='rId1' Type='x/worksheet' Target='worksheets/sheet1.xml'/>\
         {many}</Relationships>"
    );
    let (sheet, warning) = load_changed(&[("xl/_rels/workbook.xml.rels", &relations)]);
    assert!(!sheet.blocks.is_empty());
    assert_eq!(warning, WARNING);
}

/// A copy of `by_hand.xlsx` whose first sheet is packed, unlike with `changed`.
fn packed_sheet(content: &str) -> Vec<u8> {
    let file = std::fs::File::open(fixture("by_hand.xlsx")).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let file = archive.by_index_raw(index).unwrap();
        if file.name().unwrap() != "xl/worksheets/sheet1.xml" {
            out.raw_copy_file(file).unwrap();
        }
    }

    out.start_file(
        "xl/worksheets/sheet1.xml",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    out.write_all(content.as_bytes()).unwrap();

    out.finish().unwrap().into_inner()
}

/// The sizes in a zip are only claims, so they must not raise the limit for unpacking.
#[test]
fn a_false_packed_size_does_not_hide_a_zip_bomb() {
    let sheet = format!("<worksheet><sheetData/>{}</worksheet>", " ".repeat(100 << 20));
    let mut bytes = packed_sheet(&sheet);
    let name = b"xl/worksheets/sheet1.xml";
    let entry = (0..bytes.len() - 46)
        .find(|&at| bytes[at..].starts_with(b"PK\x01\x02") && bytes[at + 46..].starts_with(name))
        .unwrap();
    // The packed and the unpacked size.
    bytes[entry + 20..entry + 28].copy_from_slice(&0x4000_0000_4000_0000u64.to_le_bytes());
    let copy = std::env::temp_dir().join(format!("kilat-bomb-{}.xlsx", std::process::id()));
    std::fs::write(&copy, bytes).unwrap();
    let book = Workbook::open(&copy).unwrap();
    let result = book.load_sheet(0, &mut |_| true);
    let _ = std::fs::remove_file(copy);
    let error = format!("{:?}", result.expect_err("the part unpacks to too much"));
    assert!(error.contains("suspicious size"), "{error}");
}

#[test]
fn a_workbook_that_stops_early_has_a_warning() {
    // Every element that there is, is whole.
    let strings = "<sst><si><t>only this</t></si>";
    let (_, warning) = load_changed(&[("xl/sharedStrings.xml", strings)]);
    assert_eq!(warning, WARNING);

    let styles = "<styleSheet><cellXfs><xf numFmtId='0'/>";
    let (_, warning) = load_changed(&[("xl/styles.xml", styles)]);
    assert_eq!(warning, WARNING);

    let relations = "<Relationships><Relationship Id='rId1' Type='x/worksheet' Target='worksheets/sheet1.xml'/>\
                     <Relationship Id='rId3' Type='x/styles' Target='gone.xml'/></Relationships>";
    let (_, warning) = load_changed(&[("xl/_rels/workbook.xml.rels", relations)]);
    assert_eq!(warning, WARNING);

    for sheet in [
        "<worksheet><sheetViews/>",
        "<worksheet><sheetData><row/></sheetData>",
    ] {
        let copy = changed(&[("xl/worksheets/sheet1.xml", sheet)]);
        let book = Workbook::open(&copy).unwrap();
        let result = book.load_sheet(0, &mut |_| true);
        let _ = std::fs::remove_file(copy);
        assert!(result.is_err(), "{sheet}");
    }
}

#[test]
fn a_reference_to_a_missing_string_has_a_warning() {
    // The second row of this file refers to string 99 of 2.
    let book = Workbook::open(&fixture("by_hand.xlsx")).unwrap();
    let sheet = load(&book, 0);
    assert_eq!(text(&book, &sheet, 1, 2), "");
    assert_eq!(text(&book, &sheet, 1, 0), "1/1/1904");
    assert_eq!(book.warning(), WARNING);
}

/// A copy of `book.xls` in which one record was changed.
fn patched_xls(name: &str, change: impl Fn(&mut Vec<u8>)) -> PathBuf {
    let mut bytes = std::fs::read(fixture("book.xls")).unwrap();
    change(&mut bytes);
    let path = std::env::temp_dir().join(format!("kilat-{}-{name}.xls", std::process::id()));
    std::fs::write(&path, bytes).unwrap();

    path
}

#[test]
fn an_old_sheet_without_its_last_record_has_an_error() {
    let copy = patched_xls("end", |bytes| {
        // The end of the first sheet, right before the start of the second one.
        let end = bytes
            .windows(8)
            .rposition(|records| records == [0x0A, 0, 0, 0, 0x09, 0x08, 0x10, 0]);
        bytes[end.unwrap()] = 0xFF;
    });
    let book = Workbook::open(&copy).unwrap();
    let mut rows = 0;
    let result = book.load_sheet(0, &mut |event| {
        rows += usize::from(matches!(event, SheetEvent::Rows(_)));
        true
    });
    let _ = std::fs::remove_file(copy);
    assert!(result.is_err() && rows > 0);
}

#[test]
fn hidden_rows_are_told() {
    let data = "<row r='2' hidden='1'><c><v>1</v></c></row><row r='3'/><row r='5' ht='0' customHeight='1'/>";
    let (sheet, _) = load_changed(&[("xl/worksheets/sheet1.xml", &worksheet(data))]);
    assert_eq!(sheet.hidden, [1, 4]);

    let copy = patched_xls("hidden", |bytes| {
        // The record of the second row: its type, length and row number.
        let record = bytes
            .windows(6)
            .position(|record| record == [0x08, 0x02, 0x10, 0, 1, 0]);
        bytes[record.unwrap() + 4 + 12] |= 0x20;
    });
    let book = Workbook::open(&copy).unwrap();
    assert_eq!(load(&book, 0).hidden, [1]);
    let _ = std::fs::remove_file(copy);
}

#[test]
fn merged_ranges_do_not_overlap() {
    let range = |reference: &str| format!("<mergeCell ref='{reference}'/>");
    let ranges = ["B2:C3", "C3:D4", "A1:A9", "D1:E2", "A5:B5", "B2:C3", "A10:E10"];
    let sheet = format!(
        "<worksheet><sheetData/><mergeCells>{}</mergeCells></worksheet>",
        ranges.map(range).concat()
    );
    let (sheet, warning) = load_changed(&[("xl/worksheets/sheet1.xml", &sheet)]);
    let kept: Vec<_> = sheet
        .merges
        .iter()
        .map(|merge| (merge.first_row, merge.first_col))
        .collect();
    assert_eq!(kept, [(0, 0), (0, 3), (1, 1), (9, 0)]);
    assert_eq!(warning, WARNING);
}

#[test]
fn a_chart_part_is_read_once() {
    let (sheet, warning) = load_changed(&[("xl/drawings/d.xml", &drawing(&["rId1", "rId1", "rId1"]))]);
    assert_eq!(sheet.charts.len(), 1);
    assert_eq!(warning, WARNING);
}

/// Charts that give nothing cost as much to read as the others.
#[test]
fn chart_references_without_a_chart_count_too() {
    let mut ids = vec!["gone"; 500];
    ids.push("rId1");
    let (sheet, warning) = load_changed(&[("xl/drawings/d.xml", &drawing(&ids))]);
    assert!(sheet.charts.is_empty());
    assert_eq!(warning, WARNING);
}

#[test]
fn a_chart_has_as_many_series_as_excel_allows() {
    let area = format!("<lineChart>{}</lineChart>", POINT.repeat(1000));
    let (charts, warning) = with_area(&area);
    assert_eq!(charts[0].plots[0].series.len(), 255);
    assert_eq!(warning, WARNING);
}

#[test]
fn point_colors_take_from_the_budget_of_points() {
    let color = "<dPt><idx val='0'/><spPr><solidFill><srgbClr val='FF0000'/></solidFill></spPr></dPt>";
    // The first series leaves one point of the two million.
    let area = format!(
        "<barChart><ser><val><numLit><ptCount val='1999999'/><pt idx='0'><v>1</v></pt></numLit></val></ser><ser>{}</ser></barChart>",
        color.repeat(10)
    );
    let (charts, warning) = with_area(&area);
    assert_eq!(charts[0].plots[0].series[1].point_colors.len(), 1);
    assert_eq!(warning, WARNING);
}

#[test]
fn a_chart_value_that_cannot_be_looked_up_has_a_warning() {
    for formula in ["Gone!$A$1:$A$3", "SomeName", "'A &amp; B'!Name"] {
        let area = format!("<lineChart><ser><val><numRef><f>{formula}</f></numRef></val></ser></lineChart>");
        let (_, warning) = with_area(&area);
        assert_eq!(warning, WARNING, "{formula}");
    }
}

#[test]
fn chart_kinds_that_are_not_drawn_say_so() {
    for (element, note) in [
        ("radarChart", "Radar charts are not shown"),
        ("bubbleChart", "Bubble charts are not shown"),
        ("stockChart", "Stock charts are not shown"),
        ("surface3DChart", "Surface charts are not shown"),
        ("plotAreaRegion", "This kind of chart is not shown"),
    ] {
        let (charts, _) = with_area(&format!("<{element}>{POINT}</{element}>"));
        assert_eq!(charts[0].unsupported, Some(note));
        assert!(charts[0].plots.is_empty());
    }

    let mixed = format!("<barChart>{POINT}</barChart><radarChart>{POINT}</radarChart>");
    let (charts, _) = with_area(&mixed);
    assert_eq!(charts[0].unsupported, Some("Radar charts are not shown"));
    assert_eq!(charts[0].plots.len(), 1);
}

#[test]
fn scatter_points_are_numbered_only_without_numbers_for_x() {
    let series = |x: &str| {
        let area = format!(
            "<scatterChart><ser>{x}<yVal><numLit><pt idx='0'><v>1</v></pt></numLit></yVal></ser></scatterChart>"
        );
        with_area(&area).0.remove(0).plots.remove(0).series.remove(0)
    };
    assert!(series("").numbered);
    assert!(series("<xVal><strRef><strCache><pt idx='0'><v>a</v></pt></strCache></strRef></xVal>").numbered);
    // These name their numbers, which are not there.
    assert!(!series("<xVal><numRef><f>Gone!$A$1</f></numRef></xVal>").numbered);
    assert!(!series("<xVal><numLit><ptCount val='1'/></numLit></xVal>").numbered);
}

#[test]
fn chart_dates_count_from_the_day_of_the_workbook() {
    let area = "<lineChart><ser><cat><numRef><numCache><formatCode>yyyy-mm-dd</formatCode>\
                <pt idx='0'><v>0</v></pt></numCache></numRef></cat></ser></lineChart>";
    let (charts, _) = with_area(area);
    assert!(charts[0].date1904);
    assert_eq!(charts[0].plots[0].series[0].categories, ["1904-01-01"]);
}

#[test]
fn stops_when_asked() {
    let book = Workbook::open(&fixture("styles.xlsx")).unwrap();
    let mut events = 0;
    book.load_sheet(0, &mut |_| {
        events += 1;
        events < 2
    })
    .unwrap();
    assert_eq!(events, 2);
}

#[test]
fn other_files_give_a_clear_error() {
    for name in ["sample.docx", "old.doc", "make.py"] {
        let error = Workbook::open(&fixture(name)).err().unwrap();
        assert_eq!(error.to_string(), "This is not an Excel file.", "{name}");
    }
}

#[test]
fn damaged_files_do_not_panic() {
    let open = |path: &std::path::Path| {
        let Ok(book) = Workbook::open(path) else {
            return;
        };

        for index in 0..book.sheets().len().min(4) {
            let _ = book.load_sheet(index, &mut |event| {
                if let SheetEvent::Rows(block) = event {
                    let (first, last) = block.rows();
                    for row in (first..=last).take(500) {
                        book.for_each_cell(&block, row, &mut |_, cell| {
                            book.style(cell.style);
                            book.format(&cell);
                        });
                    }
                }

                true
            });
        }
    };

    damage::try_damaged(&fixture("book.xls"), 800, open);
    for name in ["styles.xlsx", "charts.xlsx", "by_hand.xlsx"] {
        damage::try_damaged(&fixture(name), 150, open);
        let stored = damage::store_uncompressed(&fixture(name));
        damage::try_damaged(&stored, 350, open);
        let _ = std::fs::remove_file(stored);
    }
}
