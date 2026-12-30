use calamine::{Data, Reader};
use kilat_core::office::sheet::*;
use std::path::PathBuf;

#[path = "fixtures/office/damage.rs"]
mod damage;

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
    for name in [
        "styles.xlsx",
        "charts.xlsx",
        "by_hand.xlsx",
        "view.xlsx",
        "book.xls",
    ] {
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

/// The chart part of a sheet that has one, with these series.
fn with_series(sheet: &str, series: &str) -> Vec<Chart> {
    let cells = damage::with_part(&fixture("by_hand.xlsx"), "xl/worksheets/sheet1.xml", |out| {
        out.push_str(&format!(
            "<worksheet><sheetData>{sheet}</sheetData><drawing id='rId1'/></worksheet>"
        ));
    });
    let chart = damage::with_part(&cells, "xl/charts/c.xml", |out| {
        out.push_str(&format!(
            "<chartSpace><chart><plotArea><lineChart>{series}</lineChart></plotArea></chart></chartSpace>"
        ));
    });
    let book = Workbook::open(&chart).unwrap();
    let charts = load(&book, 0).charts;
    for copy in [cells, chart] {
        let _ = std::fs::remove_file(copy);
    }

    charts
}

/// Looking at every cell of the rows for each series would take minutes here.
#[test]
fn chart_values_in_wide_rows_are_found_fast() {
    let row = format!("<row>{}</row>", "<c><v>7</v></c>".repeat(16_384));
    let series = "<ser><val><numRef><f>'A &amp; B'!$C$1:$C$40</f></numRef></val></ser>";
    let started = std::time::Instant::now();
    let charts = with_series(&row.repeat(40), &series.repeat(9000));
    assert_eq!(charts[0].plots[0].series[8999].values, [Some(7.0); 40]);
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
