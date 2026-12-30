use kilat_core::office::word::{self, *};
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

fn paragraphs(blocks: &[Block]) -> Vec<&Paragraph> {
    let paragraphs = blocks.iter().filter_map(|block| match block {
        Block::Paragraph(paragraph) => Some(paragraph),
        _ => None,
    });

    paragraphs.collect()
}

fn text(paragraph: &Paragraph) -> String {
    let parts = paragraph.content.iter().map(|inline| match inline {
        Inline::Text { text, .. } => text.as_str(),
        Inline::Tab => "\t",
        Inline::LineBreak => "\n",
        Inline::Image { .. } => "[image]",
    });

    parts.collect()
}

fn find<'a>(document: &'a Document, start: &str) -> &'a Paragraph {
    let found = paragraphs(&document.blocks)
        .into_iter()
        .find(|paragraph| text(paragraph).starts_with(start));
    found.unwrap_or_else(|| panic!("no paragraph {start:?}"))
}

fn runs(paragraph: &Paragraph) -> Vec<(&str, &TextStyle, Option<&str>)> {
    let runs = paragraph.content.iter().filter_map(|inline| match inline {
        Inline::Text { text, style, link } => Some((text.as_str(), style, link.as_deref())),
        _ => None,
    });

    runs.collect()
}

#[test]
fn styles_are_inherited() {
    let document = word::open(&fixture("sample.docx")).unwrap();
    let heading = find(&document, "Heading");
    assert_eq!(
        (heading.heading, heading.space_before, heading.space_after),
        (1, 12.0, 0.0)
    );
    let (_, style, _) = runs(heading)[0];
    assert_eq!(
        (style.size, style.color, style.bold, style.serif),
        (16.0, Some(0x2F5496), false, false)
    );

    let sub = find(&document, "Sub");
    assert_eq!((sub.heading, sub.align), (2, Align::Center));
    let (_, style, _) = runs(sub)[0];
    assert_eq!(
        (style.size, style.color, style.bold),
        (16.0, Some(0x2F5496), true)
    );

    let plain = find(&document, "Plain");
    assert_eq!((plain.space_after, plain.shade), (8.0, Some(0xEEEEEE)));
    assert_eq!((plain.indent_left, plain.indent_first), (36.0, -18.0));
    assert!((plain.line_spacing - 259.0 / 240.0).abs() < 0.001);
    let (_, style, _) = runs(plain)[0];
    assert_eq!((style.size, style.serif), (11.0, true));
    let (code, style, _) = runs(plain)[1];
    assert_eq!(code, "code");
    assert!(style.bold && style.monospace && !style.serif);
    assert_eq!(
        (style.color, style.highlight, style.script),
        (Some(0xFF0000), Some(0xFFFF00), 1)
    );
    assert_eq!(document.text_width, (11906.0 - 2880.0) / 20.0);
}

#[test]
fn text_is_shown_as_accepted() {
    let document = word::open(&fixture("sample.docx")).unwrap();
    assert_eq!(text(find(&document, "Plain")), "Plain code\t\na & baddedCAPS");

    let links = runs(find(&document, "site"));
    let links: Vec<_> = links.iter().map(|(text, _, link)| (*text, *link)).collect();
    assert_eq!(
        links,
        [
            ("site", Some("https://a.example/")),
            ("field", Some("https://b.example/#x")),
            ("7", None)
        ]
    );

    let boxed = paragraphs(&document.blocks)
        .into_iter()
        .filter(|paragraph| text(paragraph) == "boxed");
    assert_eq!(boxed.count(), 1);
    find(&document, "controlled");
}

#[test]
fn lists_are_counted() {
    let document = word::open(&fixture("sample.docx")).unwrap();
    let items = paragraphs(&document.blocks)
        .into_iter()
        .filter(|paragraph| paragraph.marker.is_some());
    let items: Vec<_> = items
        .map(|item| (item.marker.as_deref().unwrap(), text(item)))
        .collect();
    let expected = [
        ("1.", "one"),
        ("1.a)", "one a"),
        ("1.b)", "one b"),
        ("2.", "two"),
        ("2.a)", "two a"),
        ("I", "two a I"),
        ("•", "bullet"),
        ("5.", "restarted"),
        ("6.", "next"),
    ];
    assert_eq!(items, expected.map(|(marker, text)| (marker, text.to_string())));

    let second = find(&document, "one a");
    assert_eq!((second.indent_left, second.indent_first), (72.0, -18.0));
    // Neighbours of the same style stand close together.
    assert_eq!(second.space_after, 0.0);
    assert_eq!(find(&document, "next").space_after, 8.0);
}

#[test]
fn tables_and_images() {
    let document = word::open(&fixture("sample.docx")).unwrap();
    let table = document.blocks.iter().find_map(|block| match block {
        Block::Table(table) => Some(table),
        _ => None,
    });
    let table = table.unwrap();
    assert!(table.borders);
    assert_eq!(table.columns, [100.0, 150.0, 50.0]);
    let cells: Vec<Vec<_>> = table
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|cell| (cell.col_span, cell.merged_above, cell.shade))
                .collect()
        })
        .collect();
    assert_eq!(cells[0], [(2, false, Some(0x4472C4)), (1, false, Some(0x4472C4))]);
    assert_eq!(
        cells[1],
        [
            (1, false, Some(0xDDDDDD)),
            (1, false, Some(0x112233)),
            (1, true, Some(0xDDDDDD))
        ]
    );
    let first = paragraphs(&table.rows[0][0].blocks)[0];
    assert_eq!(
        (text(first), runs(first)[0].1.bold, first.space_after),
        ("wide".to_string(), true, 0.0)
    );

    let image = find(&document, "[image]");
    assert!(matches!(
        image.content[..],
        [Inline::Image {
            image: 0,
            width: 100.0,
            height: 50.0
        }]
    ));
    assert!(document.images[0].starts_with(b"\x89PNG"));
}

#[test]
fn page_break_splits_a_paragraph() {
    let document = word::open(&fixture("sample.docx")).unwrap();
    let at = document
        .blocks
        .iter()
        .position(|block| matches!(block, Block::PageBreak))
        .unwrap();
    let around = paragraphs(&document.blocks[at - 1..=at + 1]);
    assert_eq!(
        (text(around[0]), text(around[1])),
        ("before".to_string(), "after".to_string())
    );
}

#[test]
fn a_section_starts_a_page_unless_it_is_continuous() {
    let copy = damage::with_part(&fixture("sample.docx"), "word/document.xml", |out| {
        let end = |kind: &str| format!("<p><pPr><sectPr><type val=\"{kind}\"/></sectPr></pPr></p>");
        let last = "<p/><sectPr><type val=\"continuous\"/></sectPr>";
        out.push_str(&format!(
            "<document><body>{}{}{last}</body></document>",
            end("continuous"),
            end("nextPage")
        ));
    });
    let document = word::open(&copy).unwrap();
    let _ = std::fs::remove_file(copy);
    let breaks: Vec<_> = document
        .blocks
        .iter()
        .map(|block| matches!(block, Block::PageBreak))
        .collect();
    assert_eq!(breaks, [false, true, false, false]);
}

/// A document with another main part.
fn with_body(body: &str) -> Document {
    let copy = damage::with_part(&fixture("sample.docx"), "word/document.xml", |out| {
        out.push_str(&format!("<document><body>{body}</body></document>"));
    });
    let document = word::open(&copy).unwrap();
    let _ = std::fs::remove_file(copy);

    document
}

#[test]
fn a_whole_document_has_no_warning() {
    for name in ["sample.docx", "old.doc"] {
        assert_eq!(word::open(&fixture(name)).unwrap().warning, None, "{name}");
    }
}

#[test]
fn a_document_with_missing_parts_has_a_warning() {
    let unreadable = Some("Part of this document could not be read.");
    let copies = [
        damage::with_part(&fixture("sample.docx"), "word/document.xml", |out| {
            out.push_str("<document><body><p><r><t>first</t></r></p><p><r><t>second</t></r>");
        }),
        damage::with_part(&fixture("sample.docx"), "word/styles.xml", |out| {
            out.push_str("<styles><style styleId='a'></styles");
        }),
        damage::with_wrong_checksum(&fixture("sample.docx"), "Head", "Haed"),
    ];
    for copy in copies {
        let document = word::open(&copy).unwrap();
        assert!(document.blocks.len() >= 2);
        assert_eq!(document.warning.as_deref(), unreadable, "{}", copy.display());
        let _ = std::fs::remove_file(copy);
    }

    // This one says that it has more text than there is.
    let mut bytes = std::fs::read(fixture("old.doc")).unwrap();
    let stream = bytes.windows(2).position(|part| part == [0xEC, 0xA5]).unwrap();
    let length = stream + 0x4C;
    let count = u32::from_le_bytes(bytes[length..length + 4].try_into().unwrap());
    bytes[length..length + 4].copy_from_slice(&(count + 100).to_le_bytes());
    let copy = std::env::temp_dir().join(format!("kilat-short-{}.doc", std::process::id()));
    std::fs::write(&copy, bytes).unwrap();
    let document = word::open(&copy).unwrap();
    let _ = std::fs::remove_file(copy);
    assert_eq!(document.warning.as_deref(), unreadable);
    assert_eq!(text(paragraphs(&document.blocks)[0]), "Café “quoted”");
}

#[test]
fn wide_cells_do_not_add_up_without_a_limit() {
    let cell = "<tc><tcPr><gridSpan val='1000'/></tcPr><p/></tc>";
    let document = with_body(&format!("<tbl><tr>{}</tr></tbl>", cell.repeat(2000)));
    let Block::Table(table) = &document.blocks[0] else {
        panic!("no table");
    };
    let columns: usize = table.rows[0].iter().map(|cell| usize::from(cell.col_span)).sum();
    assert_eq!((columns, table.columns.len()), (1024, 1024));
    assert!(document.warning.is_some());
}

/// Each use of the marker, a link or a table grid takes memory, however often it is the same one.
#[test]
fn repeated_content_has_a_limit() {
    let marker = "x".repeat(200);
    let copy = damage::with_part(&fixture("sample.docx"), "word/numbering.xml", |out| {
        out.push_str(&format!(
            "<numbering><abstractNum abstractNumId='0'><lvl ilvl='0'><numFmt val='decimal'/>\
             <lvlText val='{marker}'/></lvl></abstractNum>\
             <num numId='1'><abstractNumId val='0'/></num></numbering>"
        ));
    });
    let item = "<p><pPr><numPr><ilvl val='0'/><numId val='1'/></numPr></pPr></p>";
    let changed = damage::with_part(&copy, "word/document.xml", |out| {
        out.push_str(&format!(
            "<document><body>{}</body></document>",
            item.repeat(400_000)
        ));
    });
    let document = word::open(&changed).unwrap();
    let _ = std::fs::remove_file(copy);
    let _ = std::fs::remove_file(changed);
    let markers = paragraphs(&document.blocks)
        .into_iter()
        .filter_map(|item| item.marker.as_ref());
    assert!(markers.map(String::len).sum::<usize>() <= 64 << 20);
    assert_eq!(
        document.warning.as_deref(),
        Some("This document is too large to show completely.")
    );
}

/// A copy of `sample.docx` with other parts, one after the other.
fn changed(parts: &[(&str, &str)]) -> PathBuf {
    let mut path = fixture("sample.docx");
    for (step, (part, content)) in parts.iter().enumerate() {
        let next = damage::with_part(&path, part, |out| out.push_str(content));
        if step > 0 {
            let _ = std::fs::remove_file(path);
        }

        path = next;
    }

    path
}

/// Reads such a copy, and tells how much memory that took.
fn open_changed(parts: &[(&str, &str)]) -> (Document, usize) {
    let copy = changed(parts);
    let (document, peak) = memory::peak_of(|| word::open(&copy).unwrap());
    let _ = std::fs::remove_file(copy);

    (document, peak)
}

fn body(content: &str) -> String {
    format!("<document><body>{content}</body></document>")
}

fn list_item(list: u32, level: u32, text: &str) -> String {
    format!("<p><pPr><numPr><ilvl val='{level}'/><numId val='{list}'/></numPr></pPr><r><t>{text}</t></r></p>")
}

#[test]
fn lists_that_link_to_one_style_share_its_levels() {
    let style = "<styles><style type='paragraph' styleId='Linked'><pPr><numPr><numId val='1'/></numPr></pPr>\
                 </style></styles>";
    let links: String = (1..500)
        .map(|id| format!("<abstractNum abstractNumId='{id}'><numStyleLink val='Linked'/></abstractNum>"))
        .collect();
    let numbering = format!(
        "<numbering><abstractNum abstractNumId='0'><lvl ilvl='0'><numFmt val='{}'/><lvlText val='%1'/></lvl>\
         </abstractNum>{links}<num numId='1'><abstractNumId val='0'/></num></numbering>",
        "x".repeat(1_000_000)
    );
    let (_, peak) = open_changed(&[("word/styles.xml", style), ("word/numbering.xml", &numbering)]);
    assert!(peak < 100 << 20, "{peak}");
}

#[test]
fn table_styles_inherit_only_the_parts_that_are_used() {
    let parts: String = (0..3000)
        .map(|part| format!("<tblStylePr type='t{part}'/>"))
        .collect();
    let children: String = (0..1000)
        .map(|child| format!("<style type='table' styleId='s{child}'><basedOn val='base'/></style>"))
        .collect();
    let styles = format!("<styles><style type='table' styleId='base'>{parts}</style>{children}</styles>");
    let (_, peak) = open_changed(&[("word/styles.xml", &styles)]);
    assert!(peak < 100 << 20, "{peak}");
}

#[test]
fn page_breaks_and_table_rows_count_against_the_limit() {
    let too_large = Some("This document is too large to show completely.");
    let breaks = format!("<p><r>{}</r></p>", "<br type='page'/>".repeat(1_100_000));
    let rows = format!("<tbl>{}</tbl>", "<tr/>".repeat(1_100_000));
    for content in [breaks, rows] {
        let (document, _) = open_changed(&[("word/document.xml", &body(&content))]);
        assert_eq!(document.warning.as_deref(), too_large);
        assert!(document.blocks.len() <= 1_000_001);
    }
}

#[test]
fn a_document_without_a_body_is_an_error() {
    let copy = changed(&[("word/document.xml", "<document/>")]);
    let result = word::open(&copy);
    let _ = std::fs::remove_file(copy);
    assert!(result.is_err());
}

#[test]
fn a_document_with_missing_pieces_has_a_warning() {
    let unreadable = Some("Part of this document could not be read.");
    let picture = |blip: &str| {
        body(&format!(
            "<p><r><drawing><graphicData><pic><blipFill>{blip}</blipFill></pic></graphicData></drawing></r></p>"
        ))
    };
    let styles_only =
        "<Relationships><Relationship Id='rId1' Type='x/styles' Target='gone.xml'/></Relationships>";
    let outside = "<Relationships><Relationship Id='rId5' Type='x/image' Target='http://a.example/i.png' \
                   TargetMode='External'/></Relationships>";
    let nowhere =
        "<Relationships><Relationship Id='rId5' Type='x/image' Target='media/gone.png'/></Relationships>";
    let deep = format!("{}<p/>{}", "<sdt>".repeat(200), "</sdt>".repeat(200));
    let cases: [&[(&str, &str)]; 8] = [
        // Every element that there is, is whole.
        &[("word/styles.xml", "<styles><style styleId='a'/>")],
        &[("word/_rels/document.xml.rels", styles_only)],
        &[("word/document.xml", &picture("<blip embed='gone'/>"))],
        &[("word/document.xml", &picture("<blip link='rId5'/>"))],
        &[
            ("word/_rels/document.xml.rels", outside),
            ("word/document.xml", &picture("<blip embed='rId5'/>")),
        ],
        &[
            ("word/_rels/document.xml.rels", nowhere),
            ("word/document.xml", &picture("<blip embed='rId5'/>")),
        ],
        &[
            ("word/media/image1.png", ""),
            ("word/document.xml", &picture("<blip embed='rId5'/>")),
        ],
        &[("word/document.xml", &body(&deep))],
    ];
    for (number, parts) in cases.iter().enumerate() {
        let (document, _) = open_changed(parts);
        assert_eq!(document.warning.as_deref(), unreadable, "case {number}");
    }
}

#[test]
fn a_level_restarts_after_the_level_that_it_names() {
    let level = |level: u32, restart: &str| {
        format!(
            "<lvl ilvl='{level}'><start val='1'/><numFmt val='decimal'/><lvlText val='%{}'/>{restart}</lvl>",
            level + 1
        )
    };
    let numbering = format!(
        "<numbering><abstractNum abstractNumId='0'>{}{}{}</abstractNum>\
         <num numId='1'><abstractNumId val='0'/></num>\
         <num numId='2'><abstractNumId val='0'/><lvlOverride ilvl='0'><startOverride val='10'/></lvlOverride>\
         </num></numbering>",
        level(0, ""),
        level(1, ""),
        // Only the first level restarts the third one.
        level(2, "<lvlRestart val='1'/>"),
    );
    let levels = [
        (1, 0),
        (1, 1),
        (1, 2),
        (1, 1),
        (1, 2),
        (1, 0),
        (1, 2),
        (2, 0),
        (1, 0),
    ];
    let items: String = levels
        .iter()
        .map(|(list, level)| list_item(*list, *level, "item"))
        .collect();
    let (document, _) = open_changed(&[
        ("word/numbering.xml", &numbering),
        ("word/document.xml", &body(&items)),
    ]);
    let markers: Vec<_> = paragraphs(&document.blocks)
        .into_iter()
        .map(|item| item.marker.as_deref().unwrap())
        .collect();
    // The last two: lists of one template count together, also after one of them restarts.
    assert_eq!(markers, ["1", "1", "1", "2", "2", "2", "1", "10", "11"]);
}

#[test]
fn each_changed_copy_has_its_own_file() {
    let copies = [0, 1].map(|_| damage::with_part(&fixture("sample.docx"), "word/document.xml", |_| {}));
    assert_ne!(copies[0], copies[1]);
    for copy in copies {
        let _ = std::fs::remove_file(copy);
    }
}

#[test]
fn old_documents_give_their_text() {
    let document = word::open(&fixture("old.doc")).unwrap();
    let texts: Vec<_> = paragraphs(&document.blocks).into_iter().map(text).collect();
    assert_eq!(texts, ["Café “quoted”", "A\tB", "Tab\there Ω\nlink", "Next"]);
    assert!(matches!(document.blocks[3], Block::PageBreak));
}

#[test]
fn other_files_give_a_clear_error() {
    for name in ["styles.xlsx", "book.xls", "make.py"] {
        let error = word::open(&fixture(name)).err().unwrap();
        assert_eq!(error.to_string(), "This is not a Word document.", "{name}");
    }
}

#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    let fixture = fixture("sample.docx");
    let copy = damage::with_part(&fixture, "word/document.xml", |out| {
        out.push_str("<document><body>");
        for tag in ["<tbl><tr><tc>", "<p><r><pict><txbxContent>", "<sdt>"] {
            out.push_str(&tag.repeat(50_000));
        }
    });
    // The size of a thread on Windows.
    let open = move || word::open(&copy).map(|_| std::fs::remove_file(copy));
    let _ = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(open)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn damaged_files_do_not_panic() {
    let open = |path: &std::path::Path| {
        let _ = word::open(path);
    };

    damage::try_damaged(&fixture("old.doc"), 1000, open);
    damage::try_damaged(&fixture("sample.docx"), 250, open);
    let stored = damage::store_uncompressed(&fixture("sample.docx"));
    damage::try_damaged(&stored, 1000, open);
    let _ = std::fs::remove_file(stored);
}
