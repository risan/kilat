//! One file with its tokens and its definitions.

use super::parsed::{Decl, Parsed, Place, Reader};
use super::tokens::{self, Token};
use super::{DefKind, Location, css, go, js, php, python, rust};
use crate::buffer::decode;
use crate::syntax::{Kind, Lang};
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// Bigger files are generated or data.
pub const MAX_FILE: u64 = 2 << 20;

/// A minified line would fill the whole list of candidates.
const MAX_PREVIEW: usize = 200;

pub struct Source {
    pub path: PathBuf,
    pub lang: Lang,
    pub text: String,
    pub tokens: Vec<Token>,
    pub parsed: Parsed,
}

impl Source {
    pub fn new(path: &Path, lang: Lang, text: String) -> Self {
        let tokens = tokens::read(lang, &text);
        let parsed = parse(lang, &text, &tokens);
        Self {
            path: path.to_owned(),
            lang,
            text,
            tokens,
            parsed,
        }
    }

    /// Whether the offset is in a style sheet, or in the `<style>` of a page.
    pub fn is_style(&self, offset: usize) -> bool {
        match self.lang {
            Lang::Css | Lang::Scss => true,
            Lang::Html | Lang::Vue => {
                let (_, styles) = elements(&self.text, &self.tokens);
                styles
                    .iter()
                    .any(|token| token.start as usize <= offset && offset <= token.end as usize)
            }
            _ => false,
        }
    }

    /// Reads a file from the disk, unless it is too big or not text.
    pub fn load(path: &Path) -> Option<Self> {
        Some(Self::from_text(path, read_text(path)?))
    }

    pub fn from_text(path: &Path, text: String) -> Self {
        let lang = Lang::detect(path, text.lines().next().unwrap_or_default());
        Self::new(path, lang, text)
    }

    pub fn slice(&self, range: &Range<usize>) -> &str {
        &self.text[range.clone()]
    }

    pub fn owner(&self, decl: &Decl) -> Option<&str> {
        decl.owner.as_ref().map(|owner| self.slice(owner))
    }

    /// Whether the declaration has this name. Members and styles compare without their sign:
    /// `->name` is `$name`, and `card` in HTML is `.card` in CSS.
    pub fn is_named(&self, decl: &Decl, name: &str) -> bool {
        let own = self.slice(&decl.name);

        if own == name {
            return true;
        }

        if own.starts_with('"') {
            // A Go import without a name goes by the last part of its path.
            return package_name(own.trim_matches('"')) == name;
        }

        let signs = ['$', '.', '#', '%', '@'];
        let loose =
            decl.member || matches!(self.lang, Lang::Css | Lang::Scss) || decl.kind == DefKind::Selector;
        loose && own.trim_start_matches(signs) == name.trim_start_matches(signs)
    }

    /// The declaration that a plain name at `offset` means: the innermost scope wins.
    pub fn visible(&self, name: &str, offset: usize) -> Option<&Decl> {
        self.parsed
            .decls
            .iter()
            .filter(|decl| !decl.member && decl.scope.contains(&offset))
            .filter(|decl| self.is_named(decl, name))
            .min_by_key(|decl| {
                // In the same scope the last one before the cursor, for languages with shadowing.
                let before = decl.name.start <= offset;
                let distance = decl.name.start.abs_diff(offset);
                (decl.scope.len(), !before, distance)
            })
    }

    /// A name that other files can see.
    pub fn exported(&self, name: &str) -> Option<&Decl> {
        self.parsed
            .decls
            .iter()
            .filter(|decl| !decl.local && !decl.member && self.is_named(decl, name))
            // A private name may stand before the one with `export`.
            .min_by_key(|decl| !decl.exported)
    }

    pub fn members<'a>(&'a self, name: &'a str, owner: Option<&'a str>) -> impl Iterator<Item = &'a Decl> {
        self.parsed.decls.iter().filter(move |decl| {
            decl.member
                && self.is_named(decl, name)
                && owner.is_none_or(|owner| self.owner(decl) == Some(owner))
        })
    }

    /// The name of the innermost type around `offset`.
    pub fn enclosing_type(&self, offset: usize) -> Option<&str> {
        let bodies = self.parsed.bodies.iter();
        let around = bodies.filter(|(_, body)| body.contains(&offset));
        around
            .min_by_key(|(_, body)| body.len())
            .map(|(name, _)| self.slice(name))
    }

    /// The names after a type that it takes members from: `extends A implements B`, `(A, B)` in
    /// Python and the traits in a PHP class.
    pub fn parents(&self, owner: &str) -> Vec<&str> {
        let bodies = self.parsed.bodies.iter();
        let Some((name, _)) = bodies.into_iter().find(|(name, _)| self.slice(name) == owner) else {
            return Vec::new();
        };
        let first = self
            .tokens
            .partition_point(|token| (token.start as usize) < name.end);
        let mut parents = Vec::new();
        let mut generics = 0;
        let mut body = false;
        let mut trait_use = false;

        for index in first..self.tokens.len().min(first + 100) {
            match self.word(index) {
                "<" => generics += 1,
                ">" => generics -= 1,
                ":" if self.lang == Lang::Python => break,
                "{" if self.lang == Lang::Php && !body => body = true,
                "{" | "function" => break,
                "use" => trait_use = body,
                ";" => trait_use = false,
                word if self.kind(index) == Some(Kind::Type) && generics == 0 && (!body || trait_use) => {
                    parents.push(word);
                }
                _ => {}
            }
        }

        parents
    }

    /// The name at a location in this file.
    pub fn name_at(&self, location: &Location) -> &str {
        let line = self.text.lines().nth(location.line).unwrap_or_default();
        let rest = line.get(location.column..).unwrap_or_default();
        let end = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .unwrap_or(rest.len());
        &rest[..end]
    }

    pub fn location(&self, decl: &Decl) -> Location {
        self.location_at(decl.name.start, decl.line, decl.kind)
    }

    pub fn location_at(&self, offset: usize, line: usize, kind: DefKind) -> Location {
        location(&self.path, &self.text, offset, line, kind)
    }

    /// The first line, for an import that means the whole file.
    pub fn start(&self) -> Location {
        self.location_at(0, 0, DefKind::Type)
    }

    /// The token that holds the offset, or the one that ends there.
    pub fn token_at(&self, offset: usize) -> Option<usize> {
        let next = self
            .tokens
            .partition_point(|token| token.start as usize <= offset);
        let index = next.checked_sub(1)?;
        let token = self.tokens[index];

        // `foo|(`: the parenthesis starts here, but the name is what the user means.
        if index > 0
            && token.start as usize == offset
            && matches!(token.kind, Kind::Punctuation | Kind::Operator)
            && self.tokens[index - 1].end as usize == offset
        {
            return Some(index - 1);
        }

        (offset <= token.end as usize).then_some(index)
    }

    pub fn word(&self, index: usize) -> &str {
        self.tokens
            .get(index)
            .map_or("", |token| &self.text[token.start as usize..token.end as usize])
    }

    pub fn kind(&self, index: usize) -> Option<Kind> {
        self.tokens.get(index).map(|token| token.kind)
    }
}

/// Reads at most `MAX_FILE` bytes: a file may grow, and not every list of files has their sizes.
pub fn read(path: &Path) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    let info = file.metadata().ok()?;

    if !info.is_file() || info.len() > MAX_FILE {
        return None;
    }

    let mut bytes = Vec::with_capacity(info.len() as usize + 1);
    file.take(MAX_FILE).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Decoded like in the editor, so that the columns are the same.
fn read_text(path: &Path) -> Option<String> {
    decode(&read(path)?).map(|(text, _, _)| text)
}

fn location(path: &Path, text: &str, offset: usize, line: usize, kind: DefKind) -> Location {
    let start = text[..offset].rfind('\n').map_or(0, |at| at + 1);
    let end = text[offset..].find('\n').map_or(text.len(), |at| offset + at);
    let preview = text[start..end].trim();
    let preview = &preview[..preview.floor_char_boundary(MAX_PREVIEW)];

    Location {
        path: path.to_owned(),
        line,
        column: offset - start,
        kind,
        preview: preview.to_owned(),
    }
}

/// The first line of a file, for an import that means all of it. Lexing the file for that would be
/// wasted.
pub fn file_start(path: &Path) -> Location {
    let text = read_text(path).unwrap_or_default();
    location(path, &text, 0, 0, DefKind::Type)
}

/// `example.com/app/db` and `example.com/db/v2` are both `db`.
fn package_name(path: &str) -> &str {
    let mut parts = path.rsplit('/');
    let last = parts.next().unwrap_or(path);
    let version = last
        .strip_prefix('v')
        .is_some_and(|rest| rest.bytes().all(|byte| byte.is_ascii_digit()));

    if version {
        parts.next().unwrap_or(last)
    } else {
        last
    }
}

pub fn parse(lang: Lang, text: &str, tokens: &[Token]) -> Parsed {
    let run = |tokens: &[Token], parse: fn(&mut Reader)| {
        let mut reader = Reader::new(text, tokens);
        parse(&mut reader);
        reader.out
    };

    match lang {
        Lang::JavaScript | Lang::Jsx | Lang::TypeScript | Lang::Tsx => run(tokens, js::parse),
        Lang::Php => run(tokens, php::parse),
        Lang::Go => run(tokens, go::parse),
        Lang::Rust => run(tokens, rust::parse),
        Lang::Python => run(tokens, python::parse),
        Lang::Css | Lang::Scss => run(tokens, css::parse),
        Lang::Markdown => run(tokens, headings),
        Lang::Html | Lang::Vue => {
            let (scripts, styles) = elements(text, tokens);
            let mut parsed = run(&scripts, js::parse);
            parsed.decls.extend(run(tokens, template_names).decls);
            parsed.decls.extend(run(&styles, css::parse).decls);
            parsed
        }
        _ => Parsed::default(),
    }
}

/// The tokens in all `<script>` and `<style>` elements.
fn elements(text: &str, tokens: &[Token]) -> (Vec<Token>, Vec<Token>) {
    let mut scripts = Vec::new();
    let mut styles = Vec::new();
    let mut index = 1;

    while index < tokens.len() {
        let token = tokens[index];
        let name = &text[token.start as usize..token.end as usize];
        let opens = token.kind == Kind::Tag && text[..token.start as usize].ends_with('<');
        index += 1;

        let target = if opens && name.eq_ignore_ascii_case("script") {
            &mut scripts
        } else if opens && name.eq_ignore_ascii_case("style") {
            &mut styles
        } else {
            continue;
        };
        let sign = |index: usize, sign: &str| {
            let token = tokens[index];
            token.kind == Kind::Punctuation && text[token.start as usize..].starts_with(sign)
        };

        while index < tokens.len() && !sign(index, ">") {
            index += 1;
        }

        index += 1;

        while index < tokens.len() {
            let closes = sign(index, "</")
                && tokens.get(index + 2).is_some_and(|token| {
                    let closing = &text[token.start as usize..token.end as usize];
                    token.kind == Kind::Tag && closing.eq_ignore_ascii_case(name)
                });

            if closes {
                break;
            }

            target.push(tokens[index]);
            index += 1;
        }
    }

    (scripts, styles)
}

/// Elements without a closing tag.
const VOID: [&str; 13] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr",
];

/// The names that `v-for="(item, index) in items"` and `#item="{ row }"` bring into a template.
/// They live in the element with the attribute.
fn template_names(reader: &mut Reader) {
    let whole = reader.whole_file();
    // The name of each open element, and the declarations in its tag.
    let mut open: Vec<(usize, Range<usize>)> = Vec::new();

    for index in 0..reader.len() {
        if !reader.is(index, b'<') {
            continue;
        }

        if reader.is(index + 1, b'/') && reader.kind(index + 2) == Some(Kind::Tag) {
            let name = reader.word(index + 2);
            let partner = open.iter().rev().take(200).position(|(tag, _)| {
                // Case does not count in HTML.
                reader.word(*tag).eq_ignore_ascii_case(name)
            });

            if let Some(steps) = partner {
                for (_, decls) in open.drain(open.len() - 1 - steps..) {
                    end_scopes(reader, decls, reader.range(index + 2).end);
                }
            }
        } else if reader.kind(index + 1) == Some(Kind::Tag) {
            let place = whole.function(reader.range(index).start..reader.text.len());
            let first = reader.out.decls.len();
            let end = read_tag(reader, index + 2, &place);
            let decls = first..reader.out.decls.len();
            let name = reader.word(index + 1);

            if reader.is(end - 1, b'/') || VOID.iter().any(|void| name.eq_ignore_ascii_case(void)) {
                end_scopes(reader, decls, reader.range(end).end);
            } else {
                open.push((index + 1, decls));
            }
        }
    }
}

fn end_scopes(reader: &mut Reader, decls: Range<usize>, end: usize) {
    for decl in &mut reader.out.decls[decls] {
        decl.scope.end = end;
    }
}

/// Adds the names in the attributes from `start`. Returns the index of the `>`.
fn read_tag(reader: &mut Reader, start: usize, place: &Place) -> usize {
    let mut index = start;

    while index < reader.len() && !reader.is(index, b'>') && !reader.is(index, b'<') {
        let word = reader.word(index);
        let attribute = reader.kind(index) == Some(Kind::Attribute);
        let directive = attribute && (word == "v-for" || word.starts_with('#') || word.starts_with("v-slot"));
        index += 1;

        // Only code has its quotes on their own; other values are one string.
        if !reader.is(index, b'=') || !matches!(reader.sign(index + 1), b'"' | b'\'') {
            continue;
        }

        let quote = reader.sign(index + 1);
        let mut names = directive;
        index += 2;

        while index < reader.len() && !reader.is(index, quote) {
            names &= reader.kind(index) != Some(Kind::Keyword);

            if names && reader.kind(index) == Some(Kind::Variable) {
                reader.add(index, DefKind::Variable, place);
            }

            index += 1;
        }

        index += 1;
    }

    index
}

fn headings(reader: &mut Reader) {
    let place = reader.whole_file();

    for index in 0..reader.len() {
        if reader.kind(index) != Some(Kind::Heading) {
            continue;
        }

        let range = reader.range(index);
        let word = reader.word(index);
        let underline = word.trim_end().bytes().all(|byte| matches!(byte, b'=' | b'-'));

        // The name of an underlined heading is the line above.
        let (line, line_start, text) = if underline {
            let above = reader.text[..range.start]
                .trim_end_matches('\n')
                .trim_end_matches('\r');
            let start = above.rfind('\n').map_or(0, |at| at + 1);
            (reader.line(index).saturating_sub(1), start, &above[start..])
        } else {
            (reader.line(index), range.start, word)
        };
        let name = text.trim().trim_matches('#').trim();
        let start = line_start + text.find(name).unwrap_or(0);

        if name.is_empty() {
            continue;
        }

        let decl = reader.add(index, DefKind::Heading, &place);
        decl.name = start..start + name.len();
        decl.line = line;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_module_paths_are_not_copied_for_each_name() {
        let path = "a.".repeat(5000);
        let names = "b, ".repeat(5000);
        let cases = [
            (Lang::Python, format!("import {path}b")),
            (Lang::Python, format!("from {path}b import {names}c")),
            (Lang::TypeScript, format!("export {{ {names} }} from \"{path}\"")),
            (Lang::Rust, format!("use {}{{{names}}};", path.replace('.', "::"))),
        ];

        for (lang, text) in cases {
            let source = Source::new(Path::new(""), lang, text);
            let imports = source.parsed.decls.iter().filter_map(|decl| decl.import.as_ref());
            let exports = source
                .parsed
                .exports
                .iter()
                .filter_map(|export| export.module.as_ref());
            let copied: usize = imports
                .map(|import| &import.module)
                .chain(exports)
                .map(String::len)
                .sum();
            assert!(copied < 1 << 20, "{lang:?} copied {copied} bytes");
        }
    }
}
