//! Reads .docx files.

use super::color::{self, Theme};
use super::docx_styles::{ParaProps, RunProps, StyleSheet, TableProps, symbol};
use super::file::SharedFile;
use super::numbering::Numbering;
use super::package::{Package, Relations};
use super::word::{
    Align, Block, Document, Inline, MAX_ITEMS, MAX_TEXT, Paragraph, TOO_LARGE, Table, TableCell, TextStyle,
    UNREADABLE,
};
use super::xml::{self, Nesting, Node, Tree};
use anyhow::{Result, bail};
use quick_xml::events::Event;
use std::collections::HashMap;
use std::io::BufRead;
use std::sync::Arc;

const EMU_PER_POINT: f32 = 12_700.0;
const MAX_IMAGE_BYTES: usize = 256 << 20;
/// Word allows 63.
const MAX_COLUMNS: usize = 1024;

struct Converter<'a> {
    package: &'a Package,
    relations: Relations,
    styles: StyleSheet,
    numbering: Numbering,
    /// Reading stops when nothing is left.
    items_left: usize,
    text_left: usize,
    images: Vec<Arc<[u8]>>,
    /// The number of each image part; None for one that cannot be read.
    image_numbers: HashMap<String, Option<usize>>,
    image_bytes_left: usize,
    /// Fields can span paragraphs (a table of contents), so they are kept here.
    fields: Vec<Field>,
    /// Fields that are still in their code, which is not shown.
    codes: usize,
    /// Style of the paragraph before, and whether it wants no space next to its own kind.
    previous: Option<(String, bool)>,
    /// Where the last section ended, with a page break that the next one may not want.
    section_break: Option<usize>,
    text_width: f32,
}

#[derive(Default)]
struct Field {
    code: String,
    has_result: bool,
    link: Option<Arc<str>>,
}

/// What a table gives to the paragraphs inside it.
#[derive(Clone, Copy, Default)]
struct Surroundings {
    in_table: bool,
    run: RunProps,
    para: ParaProps,
}

/// The content of one paragraph while it is read.
struct Line<'t> {
    content: Vec<Inline>,
    /// Positions in `content` with a page break before them.
    page_breaks: Vec<usize>,
    text_boxes: Vec<Node<'t>>,
    /// The properties of the paragraph style, below those of each run.
    base: RunProps,
}

pub fn open(file: SharedFile) -> Result<Document> {
    let package = Package::open(file)?;
    let main = package.main_part("word/document.xml");
    if !package.has(&main) || main.starts_with("xl/") || main.starts_with("ppt/") {
        bail!("This is not a Word document.");
    }

    let relations = package.relations(&main);
    let part = |kind: &str| package.related(&relations, kind);
    let theme = part("theme").map_or_else(Theme::default, |tree| Theme::read(&tree));
    let styles = StyleSheet::read(part("styles").as_ref(), &theme);
    let numbering = Numbering::read(part("numbering").as_ref(), &styles);
    let mut converter = Converter {
        package: &package,
        relations,
        styles,
        numbering,
        items_left: MAX_ITEMS,
        text_left: MAX_TEXT,
        images: Vec::new(),
        image_numbers: HashMap::new(),
        image_bytes_left: MAX_IMAGE_BYTES,
        fields: Vec::new(),
        codes: 0,
        previous: None,
        section_break: None,
        text_width: 468.0,
    };

    let mut blocks = Vec::new();
    let result = package.read(&main, |input| converter.read_body(input, &mut blocks));
    // The readable part of a damaged document is better than nothing.
    let damaged = result.is_err() || package.is_incomplete();
    if blocks.is_empty() {
        result?;
    }

    let warning = if converter.items_left == 0 {
        Some(TOO_LARGE)
    } else if damaged {
        Some(UNREADABLE)
    } else {
        None
    };

    Ok(Document {
        blocks,
        images: converter.images,
        text_width: converter.text_width,
        warning: warning.map(str::to_owned),
    })
}

impl Converter<'_> {
    /// Reads one block at a time, so that the whole XML is never in memory.
    fn read_body(&mut self, input: impl BufRead, out: &mut Vec<Block>) -> Result<()> {
        let mut reader = xml::reader(input);
        reader.config_mut().expand_empty_elements = true;
        let mut buf = Vec::new();
        let mut tree = Tree::default();
        let mut in_body = false;
        let mut has_body = false;
        let mut nesting = Nesting::default();
        while self.items_left > 0 {
            buf.clear();
            let event = reader.read_event_into(&mut buf)?;
            // A block is read to its end right here, so it does not count.
            if !(in_body && matches!(event, Event::Start(_))) {
                nesting.see(&event)?;
            }

            match event {
                Event::Start(element) if in_body => {
                    let result = tree.fill(&mut reader, Some(&element));
                    if tree.cut {
                        self.package.mark_incomplete();
                    }

                    if let Some(node) = tree.root() {
                        self.read_block(node, Surroundings::default(), out);
                    }

                    result?;
                }
                Event::Start(element) => {
                    in_body = element.local_name().as_ref() == "body";
                    has_body |= in_body;
                }
                Event::End(element) if element.local_name().as_ref() == "body" => in_body = false,
                Event::Eof if !has_body => bail!("the document has no content"),
                Event::Eof => break,
                _ => {}
            }
        }

        Ok(())
    }

    /// Counts text that the document keeps. Files can ask for the same text many times over, which
    /// takes far more memory than the file itself.
    fn take_text(&mut self, text: &str) -> bool {
        match self.text_left.checked_sub(text.len()) {
            Some(left) => self.text_left = left,
            None => self.items_left = 0,
        }

        self.items_left > 0
    }

    /// Counts one more thing that the document keeps.
    fn take_item(&mut self) -> bool {
        let left = self.items_left > 0;
        self.items_left = self.items_left.saturating_sub(1);

        left
    }

    fn read_blocks(&mut self, parent: Node, around: Surroundings, out: &mut Vec<Block>) {
        for node in parent.children() {
            self.read_block(node, around, out);
        }
    }

    fn read_block(&mut self, node: Node, around: Surroundings, out: &mut Vec<Block>) {
        match node.name() {
            "p" => self.read_paragraph(node, around, out),
            "tbl" => {
                if let Some(table) = self.read_table(node, around) {
                    self.previous = None;
                    out.push(Block::Table(table));
                }
            }
            "sectPr" if !around.in_table => {
                self.start_section(node, out);
                self.read_page_size(node);
            }
            "AlternateContent" => {
                if let Some(chosen) = choose_alternate(node) {
                    self.read_blocks(chosen, around, out);
                }
            }
            "body" | "sdt" | "sdtContent" | "customXml" | "ins" | "moveTo" => {
                self.read_blocks(node, around, out)
            }
            _ => {}
        }
    }

    /// The settings of a section come at its end, and say how it started.
    fn start_section(&mut self, section: Node, out: &mut Vec<Block>) {
        if let Some(page_break) = self.section_break.take()
            && section.child_val("type") == Some("continuous")
        {
            out.remove(page_break);
        }
    }

    fn read_page_size(&mut self, section: Node) {
        let size = |child: &str, name: &str| section.child(child)?.number::<f32>(name);
        let Some(width) = size("pgSz", "w") else {
            return;
        };

        let margins = size("pgMar", "left").unwrap_or(1440.0) + size("pgMar", "right").unwrap_or(1440.0);
        let text_width = (width - margins) / 20.0;
        if (36.0..=10_000.0).contains(&text_width) {
            self.text_width = text_width;
        }
    }

    fn read_paragraph(&mut self, node: Node, around: Surroundings, out: &mut Vec<Block>) {
        if !self.take_item() {
            return;
        }

        let settings = node.child("pPr");
        let style_id = settings.and_then(|settings| settings.child_val("pStyle"));
        let style = self.styles.paragraph(style_id);
        let style_id = style_id.unwrap_or("");
        let direct = settings.map(ParaProps::read).unwrap_or_default();
        let mut props = self.styles.para_defaults.with(around.para).with(style.para);
        let base = self.styles.run_defaults.with(around.run).with(style.run);
        let heading = direct.outline.map_or(style.heading, heading_of);

        let mut paragraph = Paragraph {
            heading,
            ..Paragraph::default()
        };
        let number = direct.number.or(style.para.number).unwrap_or(0);
        let level = direct.level.or(style.para.level).unwrap_or(0);
        if let Some(marker) = self.numbering.next(number, level) {
            // An indent of the style that chose the list wins over the one of the list.
            props = props.with(marker.para);
            if direct.number.is_none() {
                props = props.with(ParaProps {
                    left: style.para.left,
                    first: style.para.first,
                    ..ParaProps::default()
                });
            }

            let mark = settings.and_then(|settings| settings.child("rPr"));
            let mark = mark.map(|mark| self.styles.read_run(mark)).unwrap_or_default();
            let text = marker.text;
            paragraph.marker_style = base.with(mark).with(marker.run).text_style();
            paragraph.marker = Some(text).filter(|text| !text.is_empty() && self.take_text(text));
        }

        let props = props.with(direct);
        props.apply(&mut paragraph, base.text_style().size);

        let contextual = props.contextual.unwrap_or(false);
        if let Some((previous_style, previous_contextual)) = &self.previous
            && previous_style == style_id
        {
            if contextual {
                paragraph.space_before = 0.0;
            }

            if *previous_contextual && let Some(Block::Paragraph(previous)) = out.last_mut() {
                previous.space_after = 0.0;
            }
        }

        self.previous = Some((style_id.to_string(), contextual));
        if props.page_break_before == Some(true) && !around.in_table && !out.is_empty() {
            out.push(Block::PageBreak);
        }

        let mut line = Line {
            content: Vec::new(),
            page_breaks: Vec::new(),
            text_boxes: Vec::new(),
            base,
        };
        self.read_inline(node, None, &mut line);
        if around.in_table {
            line.page_breaks.clear();
        }

        push_paragraph(paragraph, line.content, &line.page_breaks, out);
        for text_box in line.text_boxes {
            self.previous = None;
            self.read_blocks(text_box, around, out);
        }

        if let Some(section) = settings.and_then(|settings| settings.child("sectPr"))
            && !around.in_table
        {
            self.start_section(section, out);
            self.section_break = Some(out.len());
            out.push(Block::PageBreak);
        }
    }

    /// Reads the runs in a paragraph, a link, or any other element that can hold runs.
    fn read_inline<'t>(&mut self, parent: Node<'t>, link: Option<&Arc<str>>, line: &mut Line<'t>) {
        for node in parent.children() {
            match node.name() {
                "r" => self.read_run(node, link, line),
                "hyperlink" => {
                    let target = self.link_target(node);
                    self.read_inline(node, target.as_ref().or(link), line);
                }
                "fldSimple" => {
                    let target = node.attr("instr").and_then(parse_link);
                    self.read_inline(node, target.as_ref().or(link), line);
                }
                "AlternateContent" => {
                    if let Some(chosen) = choose_alternate(node) {
                        self.read_inline(chosen, link, line);
                    }
                }
                // Removed text and settings.
                "del" | "moveFrom" | "pPr" | "rPr" | "sdtPr" | "sdtEndPr" => {}
                _ => self.read_inline(node, link, line),
            }
        }
    }

    fn link_target(&mut self, node: Node) -> Option<Arc<str>> {
        let address = node
            .attr("id")
            .and_then(|id| self.relations.get(id))
            .map(|relation| &*relation.target);
        let target: Arc<str> = match (address, node.attr("anchor")) {
            (Some(address), Some(anchor)) if !address.contains('#') => format!("{address}#{anchor}").into(),
            (Some(address), _) => address.into(),
            (None, Some(anchor)) => format!("#{anchor}").into(),
            (None, None) => return None,
        };

        self.take_text(&target).then_some(target)
    }

    fn read_run<'t>(&mut self, run: Node<'t>, link: Option<&Arc<str>>, line: &mut Line<'t>) {
        let mut props = line.base;
        if let Some(settings) = run.child("rPr") {
            let style = settings.child_val("rStyle").map(|id| self.styles.character(id));
            props = props
                .with(style.unwrap_or_default())
                .with(self.styles.read_run(settings));
        }

        if props.hidden == Some(true) {
            return;
        }

        self.read_run_content(run, &props, link, line);
    }

    fn read_run_content<'t>(
        &mut self,
        run: Node<'t>,
        props: &RunProps,
        link: Option<&Arc<str>>,
        line: &mut Line<'t>,
    ) {
        for node in run.children() {
            match node.name() {
                "fldChar" => self.read_field_mark(node.attr("fldCharType").unwrap_or("")),
                "instrText" => {
                    if let Some(field) = self.fields.last_mut().filter(|field| !field.has_result) {
                        field.code.push_str(node.text());
                    }
                }
                _ if self.codes > 0 => {}
                "t" => self.push_text(node.text(), props, link, line),
                "noBreakHyphen" => self.push_text("\u{2011}", props, link, line),
                "sym" => {
                    let code = node
                        .attr("char")
                        .and_then(|code| u32::from_str_radix(code, 16).ok());
                    if let Some(char) = code.and_then(|code| symbol(code, node.attr("font").unwrap_or(""))) {
                        self.push_text(char.encode_utf8(&mut [0; 4]), props, link, line);
                    }
                }
                "tab" | "ptab" => self.push(Inline::Tab, line),
                "br" => match node.attr("type") {
                    Some("page") => {
                        if self.take_item() {
                            line.page_breaks.push(line.content.len());
                        }
                    }
                    _ => self.push(Inline::LineBreak, line),
                },
                "cr" => self.push(Inline::LineBreak, line),
                // Text with its pronunciation above it, which is left out.
                "ruby" => {
                    if let Some(base) = node.child("rubyBase") {
                        self.read_inline(base, link, line);
                    }
                }
                "drawing" | "pict" | "object" => self.read_graphics(node, None, line),
                "AlternateContent" => {
                    if let Some(chosen) = choose_alternate(node) {
                        self.read_run_content(chosen, props, link, line);
                    }
                }
                _ => {}
            }
        }
    }

    fn read_field_mark(&mut self, kind: &str) {
        match kind {
            "begin" => {
                self.fields.push(Field::default());
                self.codes += 1;
            }
            "separate" => {
                if let Some(field) = self.fields.last_mut().filter(|field| !field.has_result) {
                    field.has_result = true;
                    field.link = parse_link(&field.code);
                    self.codes -= 1;
                }
            }
            "end" => {
                let unfinished = self.fields.pop().is_some_and(|field| !field.has_result);
                self.codes -= usize::from(unfinished);
            }
            _ => {}
        }
    }

    fn push(&mut self, inline: Inline, line: &mut Line) {
        if self.take_item() {
            line.content.push(inline);
        }
    }

    fn push_text(&mut self, text: &str, props: &RunProps, link: Option<&Arc<str>>, line: &mut Line) {
        if text.is_empty() {
            return;
        }

        let text = if props.caps == Some(true) {
            text.to_uppercase()
        } else {
            text.to_string()
        };
        if !self.take_text(&text) {
            return;
        }

        let style = props.text_style();
        let link = link.or_else(|| {
            self.fields
                .iter()
                .rev()
                .take(8)
                .find_map(|field| field.link.as_ref())
        });
        // Word splits text at every edit. Joined again it takes less memory and draws faster.
        let new_page = line.page_breaks.last() == Some(&line.content.len());
        if let Some(Inline::Text {
            text: last,
            style: last_style,
            link: last_link,
        }) = line.content.last_mut()
            && !new_page
            && *last_style == style
            && last_link.as_ref() == link
        {
            last.push_str(&text);
            return;
        }

        let link = link.cloned();
        self.push(Inline::Text { text, style, link }, line);
    }

    /// Looks for pictures and text boxes in a drawing. `size` is that of the drawing, in points.
    fn read_graphics<'t>(&mut self, parent: Node<'t>, size: Option<(f32, f32)>, line: &mut Line<'t>) {
        let mut size = size;
        for node in parent.children() {
            match node.name() {
                "extent" => size = emu_size(node),
                "txbxContent" => line.text_boxes.push(node),
                "AlternateContent" => {
                    if let Some(chosen) = choose_alternate(node) {
                        self.read_graphics(chosen, size, line);
                    }
                }
                "pic" => {
                    // In a group, each picture has its own size.
                    let own = node
                        .child("spPr")
                        .and_then(|shape| shape.child("xfrm")?.child("ext"));
                    let size = if parent.name() == "graphicData" {
                        size
                    } else {
                        own.and_then(emu_size)
                    };
                    // A linked picture has no `embed`, and is not shown.
                    match node.find("blip").and_then(|blip| blip.attr("embed")) {
                        Some(id) => self.push_image(id, size, line),
                        None => self.package.mark_incomplete(),
                    }
                }
                "shape" | "rect" => self.read_graphics(node, node.attr("style").and_then(vml_size), line),
                "imagedata" => {
                    if let Some(id) = node.attr("id") {
                        self.push_image(id, size, line);
                    }
                }
                _ => self.read_graphics(node, size, line),
            }
        }
    }

    fn push_image(&mut self, id: &str, size: Option<(f32, f32)>, line: &mut Line) {
        let Some(relation) = self.relations.get(id).filter(|relation| !relation.external) else {
            self.package.mark_incomplete();
            return;
        };

        let image = match self.image_numbers.get(&relation.target) {
            Some(number) => *number,
            None => {
                let bytes = self.package.bytes(&relation.target, self.image_bytes_left);
                let bytes = bytes.ok().flatten().filter(|bytes| !bytes.is_empty());
                let number = bytes.map(|bytes| {
                    self.image_bytes_left -= bytes.len();
                    self.images.push(bytes.into());
                    self.images.len() - 1
                });
                self.image_numbers.insert(relation.target.clone(), number);
                number
            }
        };

        let Some(image) = image else {
            self.package.mark_incomplete();
            return;
        };

        let (width, height) = size.unwrap_or_default();
        self.push(Inline::Image { image, width, height }, line);
    }

    fn read_table(&mut self, node: Node, around: Surroundings) -> Option<Table> {
        let settings = node.child("tblPr");
        let style = settings.and_then(|settings| settings.child_val("tblStyle"));
        let style = self.styles.table(style);
        let borders = settings
            .and_then(|settings| settings.child("tblBorders"))
            .map(has_borders);
        let look = Look::read(settings.and_then(|settings| settings.child("tblLook")));

        let grid = node.child("tblGrid").into_iter().flat_map(Node::children);
        let widths = grid.filter(|column| column.name() == "gridCol");
        let mut table = Table {
            columns: widths
                .map(|column| twips(column.number("w").unwrap_or(0.0)).clamp(0.0, 10_000.0))
                .take(MAX_COLUMNS)
                .collect(),
            rows: Vec::new(),
            borders: borders.unwrap_or(style.borders),
        };

        let mut row_nodes = Vec::new();
        collect(node, "tr", &mut row_nodes);
        let row_count = row_nodes.len();
        for (index, row) in row_nodes.into_iter().enumerate() {
            let settings = row.child("trPr");
            if settings.is_some_and(|settings| settings.child("del").is_some()) {
                continue;
            }

            if !self.take_item() {
                break;
            }

            let mut cells = Vec::new();
            let mut columns_left = MAX_COLUMNS as u16;
            let skipped = settings.and_then(|settings| settings.child("gridBefore")?.number::<u16>("val"));
            if let Some(span) = skipped.filter(|span| *span > 0) {
                let span = span.min(columns_left);
                columns_left -= span;
                cells.push(TableCell {
                    col_span: span,
                    ..TableCell::default()
                });
            }

            let mut cell_nodes = Vec::new();
            collect(row, "tc", &mut cell_nodes);
            let cell_count = cell_nodes.len();
            for (column, cell) in cell_nodes.into_iter().enumerate() {
                if columns_left == 0 {
                    self.package.mark_incomplete();
                    break;
                }

                if !self.take_item() {
                    break;
                }

                let conditions = look.conditions(index, row_count, column, cell_count);
                let props = style.for_cell(&conditions);
                table.borders |= cell
                    .child("tcPr")
                    .and_then(|settings| settings.child("tcBorders"))
                    .is_some_and(has_borders);
                let mut cell = self.read_cell(cell, props, around);
                cell.col_span = cell.col_span.min(columns_left);
                columns_left -= cell.col_span;
                cells.push(cell);
            }

            table.rows.push(cells);
        }

        if table.rows.is_empty() {
            return None;
        }

        complete_columns(&mut table, node, self.text_width);
        // One wide cell can ask for all columns.
        self.items_left = self.items_left.saturating_sub(table.columns.len());
        Some(table)
    }

    fn read_cell(&mut self, cell: Node, props: TableProps, around: Surroundings) -> TableCell {
        let settings = cell.child("tcPr");
        let setting = |name: &str| settings.and_then(|settings| settings.child(name));
        let shade = setting("shd").map_or(props.shade, |shade| shade.attr("fill").and_then(color::parse_hex));
        let around = Surroundings {
            in_table: true,
            run: around.run.with(props.run),
            para: around.para.with(props.para),
        };

        let mut blocks = Vec::new();
        self.previous = None;
        self.read_blocks(cell, around, &mut blocks);
        TableCell {
            blocks,
            col_span: setting("gridSpan")
                .and_then(|span| span.number::<u16>("val"))
                .unwrap_or(1)
                .max(1),
            merged_above: setting("vMerge").is_some_and(|merge| merge.val() != Some("restart")),
            shade,
        }
    }
}

/// Which special parts of a table style are on.
struct Look {
    first_row: bool,
    last_row: bool,
    first_column: bool,
    last_column: bool,
    bands: bool,
}

impl Look {
    fn read(node: Option<Node>) -> Look {
        let mask = node
            .and_then(|node| u32::from_str_radix(node.val()?, 16).ok())
            .unwrap_or(0);
        let on = |name: &str, bit: u32| match node.and_then(|node| node.attr(name)) {
            Some(value) => matches!(value, "1" | "true" | "on"),
            None => mask & bit != 0,
        };

        Look {
            first_row: on("firstRow", 0x20),
            last_row: on("lastRow", 0x40),
            first_column: on("firstColumn", 0x80),
            last_column: on("lastColumn", 0x100),
            bands: node.is_some() && !on("noHBand", 0x200),
        }
    }

    /// The parts of the table style for a cell, the most important one last.
    fn conditions(&self, row: usize, rows: usize, column: usize, columns: usize) -> Vec<&'static str> {
        let mut conditions = Vec::new();
        let header = usize::from(self.first_row);
        if self.bands && row >= header {
            conditions.push(if (row - header).is_multiple_of(2) {
                "band1Horz"
            } else {
                "band2Horz"
            });
        }

        if self.first_column && column == 0 {
            conditions.push("firstCol");
        }

        if self.last_column && column + 1 == columns {
            conditions.push("lastCol");
        }

        if self.first_row && row == 0 {
            conditions.push("firstRow");
        }

        if self.last_row && row + 1 == rows {
            conditions.push("lastRow");
        }

        conditions
    }
}

/// Splits the content at its page breaks.
fn push_paragraph(
    mut paragraph: Paragraph,
    content: Vec<Inline>,
    page_breaks: &[usize],
    out: &mut Vec<Block>,
) {
    if page_breaks.is_empty() {
        paragraph.content = content;
        out.push(Block::Paragraph(paragraph));
        return;
    }

    let mut content = content.into_iter();
    let mut taken = 0;
    for at in page_breaks {
        paragraph.content = content.by_ref().take(at - taken).collect();
        taken = *at;
        if !paragraph.content.is_empty() {
            out.push(Block::Paragraph(paragraph.clone()));
            paragraph.marker = None;
            paragraph.space_before = 0.0;
        }

        out.push(Block::PageBreak);
    }

    paragraph.content = content.collect();
    if !paragraph.content.is_empty() {
        out.push(Block::Paragraph(paragraph));
    }
}

/// Of the versions of the same content, the first one if this reader understands it.
fn choose_alternate(node: Node) -> Option<Node> {
    let known = |node: &Node| {
        node.descendants()
            .any(|node| matches!(node.name(), "blip" | "txbxContent" | "t" | "imagedata"))
    };
    let choice = node.children().filter(|node| node.name() == "Choice").find(known);

    choice.or_else(|| node.child("Fallback"))
}

/// Finds rows or cells, which can be wrapped in content controls.
fn collect<'t>(parent: Node<'t>, name: &str, found: &mut Vec<Node<'t>>) {
    for node in parent.children() {
        match node.name() {
            node_name if node_name == name => found.push(node),
            "sdt" | "sdtContent" | "customXml" | "ins" => collect(node, name, found),
            _ => {}
        }
    }
}

/// Fills in what the grid of the table does not say.
fn complete_columns(table: &mut Table, node: Node, text_width: f32) {
    let spans = |row: &Vec<TableCell>| row.iter().map(|cell| usize::from(cell.col_span)).sum::<usize>();
    let count = table
        .rows
        .iter()
        .map(spans)
        .max()
        .unwrap_or(0)
        .clamp(1, MAX_COLUMNS);
    if table.columns.len() >= count && table.columns.iter().all(|width| *width > 0.0) {
        return;
    }

    let mut cells = Vec::new();
    if let Some(row) = node.child("tr") {
        collect(row, "tc", &mut cells);
    }

    let given = cells.iter().map(|cell| {
        let width = cell.child("tcPr")?.child("tcW")?;
        width
            .number::<f32>("w")
            .filter(|_| width.attr("type") == Some("dxa"))
            .map(twips)
    });
    let given: Vec<f32> = given
        .map(|width| width.unwrap_or(0.0).clamp(0.0, 10_000.0))
        .collect();
    table.columns.resize(count.max(table.columns.len()), 0.0);
    let even = text_width / table.columns.len() as f32;
    let use_given = given.len() == table.columns.len();
    for (index, width) in table
        .columns
        .iter_mut()
        .enumerate()
        .filter(|(_, width)| **width <= 0.0)
    {
        *width = if use_given && given[index] > 0.0 {
            given[index]
        } else {
            even
        };
    }
}

pub fn has_borders(borders: Node) -> bool {
    borders
        .children()
        .any(|edge| !matches!(edge.val(), None | Some("nil" | "none")))
}

/// 1 to 6 for an outline level, which starts at 0. Level 9 is normal text.
pub fn heading_of(outline: u8) -> u8 {
    if outline >= 9 { 0 } else { (outline + 1).min(6) }
}

pub fn twips(value: f32) -> f32 {
    value / 20.0
}

fn emu_size(node: Node) -> Option<(f32, f32)> {
    let side = |name: &str| Some((node.number::<f32>(name)? / EMU_PER_POINT).clamp(0.0, 10_000.0));
    Some((side("cx")?, side("cy")?))
}

/// The size in a style such as `width:120pt;height:3in`.
fn vml_size(style: &str) -> Option<(f32, f32)> {
    let side = |name: &str| {
        let mut settings = style.split(';').filter_map(|setting| setting.split_once(':'));
        let (_, value) = settings.find(|(key, _)| key.trim() == name)?;
        let value = value.trim();
        let digits = value.trim_end_matches(|char: char| char.is_ascii_alphabetic());
        let points = match &value[digits.len()..] {
            "in" => 72.0,
            "cm" => 28.35,
            "mm" => 2.835,
            "px" | "" => 0.75,
            _ => 1.0,
        };
        Some((digits.parse::<f32>().ok()? * points).clamp(0.0, 10_000.0))
    };

    Some((side("width")?, side("height")?))
}

/// The target of a field code such as `HYPERLINK "https://example.com" \l "part"`.
fn parse_link(code: &str) -> Option<Arc<str>> {
    let rest = code.trim_start().strip_prefix("HYPERLINK")?;
    let mut address = String::new();
    let mut anchor = false;
    // The parts between the quotes are the odd ones.
    for (index, part) in rest.split('"').enumerate() {
        if index % 2 == 0 {
            anchor = part.contains("\\l");
            if part.contains("\\o") || part.contains("\\t") {
                break;
            }
        } else if anchor {
            address.push('#');
            address.push_str(part);
        } else if address.is_empty() {
            address.push_str(part);
        }
    }

    (!address.is_empty()).then(|| address.into())
}

/// Used by `ParaProps::read`.
pub fn read_align(value: &str) -> Align {
    match value {
        "center" => Align::Center,
        "right" | "end" => Align::Right,
        "both" | "distribute" => Align::Justify,
        _ => Align::Left,
    }
}

impl RunProps {
    pub fn text_style(&self) -> TextStyle {
        TextStyle {
            // Without any size, Word uses 10 points.
            size: self.size.unwrap_or(10.0),
            bold: self.bold.unwrap_or(false),
            italic: self.italic.unwrap_or(false),
            underline: self.underline.unwrap_or(false),
            strike: self.strike.unwrap_or(false),
            color: self.color.flatten(),
            highlight: self.highlight.flatten(),
            script: self.script.unwrap_or(0),
            monospace: self.font.is_some_and(|font| font.monospace),
            serif: self.font.is_some_and(|font| font.serif),
        }
    }
}
