//! A flat, read-only tree for the small XML parts. Names lose their namespace prefix.

use anyhow::{Result, bail};
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use std::io::BufRead;

/// Deeper elements are dropped, so that code which follows the tree recursively stays safe.
const MAX_DEPTH: usize = 128;
const MAX_NODES: usize = 4_000_000;

type Span = (u32, u32);

struct NodeData {
    name: Span,
    attrs: Span,
    text: Span,
    /// Index after the last descendant. The first child, if any, is the next node.
    end: u32,
}

#[derive(Default)]
pub struct Tree {
    /// Elements that were too deep are missing.
    pub cut: bool,
    nodes: Vec<NodeData>,
    attrs: Vec<(Span, Span)>,
    /// Names and attribute values.
    strings: String,
    /// The text of an element, with that of its descendants, is one slice of this.
    text: String,
}

#[derive(Clone, Copy)]
pub struct Node<'a> {
    tree: &'a Tree,
    index: u32,
}

pub fn reader<R: BufRead>(input: R) -> Reader<R> {
    let mut reader = Reader::from_reader(input);
    let config = reader.config_mut();
    config.check_end_names = false;
    config.allow_unmatched_ends = true;
    config.allow_dangling_amp = true;

    reader
}

/// Fails at the end of a part that stops inside an element, which the XML reader itself accepts.
#[derive(Default)]
pub struct Nesting(usize);

impl Nesting {
    pub fn see(&mut self, event: &Event) -> Result<()> {
        match event {
            Event::Start(_) => self.0 += 1,
            Event::End(_) => self.0 = self.0.saturating_sub(1),
            Event::Eof if self.0 > 0 => bail!("a part of the file is incomplete"),
            _ => {}
        }

        Ok(())
    }
}

pub fn push_reference(out: &mut String, reference: &BytesRef) {
    let known = match &**reference {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => reference.resolve_char_ref().ok().flatten(),
    };

    out.extend(known);
}

/// The value of an attribute, found by its name without the prefix.
pub fn attribute<'a>(element: &'a BytesStart, name: &str) -> Option<std::borrow::Cow<'a, str>> {
    let mut attributes = element.attributes();
    let found = attributes
        .with_checks(false)
        .flatten()
        .find(|attribute| local(attribute.key.as_ref()) == name)?;

    Some(
        found
            .normalized_value(XmlVersion::Implicit1_0)
            .unwrap_or_else(|_| found.value.clone()),
    )
}

pub fn local(name: &str) -> &str {
    match name.rfind(':') {
        Some(colon) => &name[colon + 1..],
        None => name,
    }
}

impl Tree {
    /// Reads `root`, whose start tag was just read, up to its end tag. Without a `root` it reads
    /// everything. After an error the tree holds what came before it.
    pub fn fill<R: BufRead>(&mut self, reader: &mut Reader<R>, root: Option<&BytesStart>) -> Result<()> {
        self.nodes.clear();
        self.attrs.clear();
        self.strings.clear();
        self.text.clear();
        self.cut = false;

        let mut open = Vec::new();
        if let Some(root) = root {
            open.push(self.add(root)?);
        }

        let result = self.fill_open(reader, &mut open, root.is_some());
        while let Some(index) = open.pop() {
            self.close(index);
        }

        result
    }

    fn fill_open<R: BufRead>(
        &mut self,
        reader: &mut Reader<R>,
        open: &mut Vec<usize>,
        stop_when_closed: bool,
    ) -> Result<()> {
        let mut buf = Vec::new();
        let mut too_deep = 0usize;
        loop {
            buf.clear();
            match reader.read_event_into(&mut buf)? {
                Event::Start(_) if too_deep > 0 || open.len() >= MAX_DEPTH => {
                    too_deep += 1;
                    self.cut = true;
                }
                Event::End(_) if too_deep > 0 => {
                    too_deep -= 1;
                }
                Event::Start(element) => {
                    self.drop_blank_text(open);
                    open.push(self.add(&element)?);
                }
                Event::Empty(element) if too_deep == 0 => {
                    self.drop_blank_text(open);
                    let index = self.add(&element)?;
                    self.close(index);
                }
                Event::End(_) => {
                    if let Some(index) = open.pop() {
                        self.close(index);
                    }

                    if stop_when_closed && open.is_empty() {
                        return Ok(());
                    }
                }
                Event::Text(text) if too_deep == 0 => {
                    let has_children = open.last().is_some_and(|index| index + 1 < self.nodes.len());
                    if !has_children || !text.trim_ascii().is_empty() {
                        self.text.push_str(&text.xml10_content());
                    }
                }
                Event::CData(text) if too_deep == 0 => {
                    self.text.push_str(&text.xml10_content());
                }
                Event::GeneralRef(reference) if too_deep == 0 => {
                    push_reference(&mut self.text, &reference);
                }
                Event::Eof if !open.is_empty() => bail!("a part of the file is incomplete"),
                Event::Eof => return Ok(()),
                _ => {}
            }

            if self.text.len().max(self.strings.len()) > u32::MAX as usize / 2 {
                bail!("a part of the file is too large");
            }
        }
    }

    /// White space between the start of an element and its first child is only indentation.
    fn drop_blank_text(&mut self, open: &[usize]) {
        let Some(&parent) = open.last() else {
            return;
        };

        let start = self.nodes[parent].text.0 as usize;
        if parent + 1 == self.nodes.len() && self.text[start..].trim_ascii().is_empty() {
            self.text.truncate(start);
        }
    }

    fn add(&mut self, element: &BytesStart) -> Result<usize> {
        if self.nodes.len() >= MAX_NODES {
            bail!("a part of the file has too many elements");
        }

        let name = self.intern(element.local_name().as_ref());
        let first_attr = self.attrs.len() as u32;
        for attribute in element.attributes().with_checks(false).flatten() {
            let key = self.intern(local(attribute.key.as_ref()));
            let value = match attribute.normalized_value(XmlVersion::Implicit1_0) {
                Ok(value) => self.intern(&value),
                Err(_) => self.intern(&attribute.value),
            };
            self.attrs.push((key, value));
        }

        let text = self.text.len() as u32;
        let index = self.nodes.len();
        self.nodes.push(NodeData {
            name,
            attrs: (first_attr, self.attrs.len() as u32),
            text: (text, text),
            end: index as u32 + 1,
        });

        Ok(index)
    }

    fn close(&mut self, index: usize) {
        self.nodes[index].text.1 = self.text.len() as u32;
        self.nodes[index].end = self.nodes.len() as u32;
    }

    fn intern(&mut self, text: &str) -> Span {
        let start = self.strings.len() as u32;
        self.strings.push_str(text);

        (start, self.strings.len() as u32)
    }

    pub fn root(&self) -> Option<Node<'_>> {
        if self.nodes.is_empty() {
            return None;
        }

        Some(Node { tree: self, index: 0 })
    }
}

impl<'a> Node<'a> {
    fn data(self) -> &'a NodeData {
        &self.tree.nodes[self.index as usize]
    }

    pub fn name(self) -> &'a str {
        let (start, end) = self.data().name;
        &self.tree.strings[start as usize..end as usize]
    }

    pub fn text(self) -> &'a str {
        let (start, end) = self.data().text;
        &self.tree.text[start as usize..end as usize]
    }

    pub fn attr(self, name: &str) -> Option<&'a str> {
        let (first, last) = self.data().attrs;
        let strings = &self.tree.strings;
        self.tree.attrs[first as usize..last as usize]
            .iter()
            .find(|(key, _)| &strings[key.0 as usize..key.1 as usize] == name)
            .map(|(_, value)| &strings[value.0 as usize..value.1 as usize])
    }

    pub fn number<T: std::str::FromStr>(self, name: &str) -> Option<T> {
        self.attr(name)?.trim().parse().ok()
    }

    /// The `val` attribute, which most settings use.
    pub fn val(self) -> Option<&'a str> {
        self.attr("val")
    }

    pub fn children(self) -> impl Iterator<Item = Node<'a>> {
        let end = self.data().end;
        let mut next = self.index + 1;
        std::iter::from_fn(move || {
            if next >= end {
                return None;
            }

            let node = Node {
                tree: self.tree,
                index: next,
            };
            next = node.data().end;
            Some(node)
        })
    }

    pub fn descendants(self) -> impl Iterator<Item = Node<'a>> {
        (self.index + 1..self.data().end).map(move |index| Node {
            tree: self.tree,
            index,
        })
    }

    pub fn child(self, name: &str) -> Option<Node<'a>> {
        self.children().find(|node| node.name() == name)
    }

    pub fn find(self, name: &str) -> Option<Node<'a>> {
        self.descendants().find(|node| node.name() == name)
    }

    /// An on/off setting: `<b/>` and `<b val="1"/>` are on, a missing element is None.
    pub fn flag(self, name: &str) -> Option<bool> {
        let value = self.child(name)?.val();
        Some(!matches!(value, Some("0" | "false" | "off" | "none")))
    }

    pub fn child_val(self, name: &str) -> Option<&'a str> {
        self.child(name)?.val()
    }
}
