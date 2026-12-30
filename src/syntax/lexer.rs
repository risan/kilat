//! What all lexers share: the stack of contexts, the regions of embedded languages and the
//! small readers for words, numbers, strings and comments.

use super::{Kind, Lang, Span, StateId};
use super::{common, css, go, html, js, json, markdown, php, python, rust, shell, sql, toml, yaml};
use memchr::{memchr, memchr_iter, memchr2};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// What the lexer is inside of. It picks the function that reads the next bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Mode {
    /// Text of a language that we don't know, in a Markdown fence.
    Plain,
    /// `/* */`
    Comment,
    /// `/** */`
    DocComment,
    /// A quoted string with backslash escapes that goes on after a line ending in `\`.
    /// `tag` is the quote.
    ContinuedString,
    Js,
    JsTemplate,
    JsxTag,
    JsxText,
    JsxString,
    Html,
    HtmlTag,
    HtmlValue,
    HtmlComment,
    HtmlCdata,
    Css,
    Php,
    PhpSingleQuoted,
    PhpString,
    PhpHeredoc,
    PhpNowdoc,
    Go,
    GoRawString,
    Rust,
    RustString,
    RustRawString,
    NestedComment,
    RustAttribute,
    Python,
    PythonString,
    PythonFormat,
    Markdown,
    /// Below the base frame of the fenced language. `tag` is the fence character and its count.
    MarkdownFence,
    Json,
    Yaml,
    YamlBlock,
    YamlString,
    Toml,
    TomlString,
    Shell,
    ShellSingleQuoted,
    ShellString,
    ShellHeredoc,
    Sql,
    SqlString,
    /// A language that is only a table of rules.
    Common,
    /// `tag` is the index of its string or comment in the rules.
    CommonBlock,
    Diff,
}

/// What ends the region of an embedded language.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Term {
    /// Not the base of a region.
    None,
    /// The Markdown lexer looks for the closing fence at the start of each line.
    Fence,
    /// `?>`, which the PHP lexer finds itself because strings may hold it.
    Php,
    /// The closing parenthesis of a Blade directive, found by the PHP lexer.
    Arguments,
    Script,
    Style,
    DoubleQuote,
    SingleQuote,
    /// `}}`
    Mustache,
    /// `!!}`
    Bang,
    EndPhp,
}

/// What came before, as far as it changes the meaning of what follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Prev {
    /// The start of a statement, a member or a declaration.
    Start,
    /// Something that has a value: a name, a literal, a closing bracket.
    Value,
    /// Something that wants a value next.
    Op,
    Dot,
    /// `Name::`
    Path,
    /// A keyword that names a function next.
    Func,
    /// A keyword that names a type next.
    Type,
    /// A keyword that names a variable next.
    Let,
    /// A keyword that names a constant next.
    Const,
    Case,
    Import,
    Arrow,
    Attribute,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Frame {
    /// Meaning depends on the mode: a quote, a hash of a heredoc name, a history of brackets.
    pub tag: u32,
    /// Open brackets that did not get a frame of their own.
    pub parens: u16,
    pub flags: u8,
    pub mode: Mode,
    pub lang: Lang,
    pub prev: Prev,
    pub term: Term,
    /// Open `?` that wait for their `:`.
    pub ternary: u8,
}

impl Frame {
    pub fn new(mode: Mode, lang: Lang) -> Self {
        Self {
            tag: 0,
            parens: 0,
            flags: 0,
            mode,
            lang,
            prev: Prev::Start,
            term: Term::None,
            ternary: 0,
        }
    }

    /// The first frame of a language.
    pub fn base(lang: Lang) -> Self {
        let mode = match lang {
            Lang::Plain => Mode::Plain,
            Lang::JavaScript | Lang::Jsx | Lang::TypeScript | Lang::Tsx => Mode::Js,
            Lang::Php => Mode::Php,
            Lang::Go => Mode::Go,
            Lang::Rust => Mode::Rust,
            Lang::Python => Mode::Python,
            Lang::Html | Lang::Vue | Lang::Xml => Mode::Html,
            Lang::Css | Lang::Scss => Mode::Css,
            Lang::Markdown => Mode::Markdown,
            Lang::Json => Mode::Json,
            Lang::Yaml => Mode::Yaml,
            Lang::Toml => Mode::Toml,
            Lang::Shell => Mode::Shell,
            Lang::Sql => Mode::Sql,
            Lang::Diff => Mode::Diff,
            _ => Mode::Common,
        };

        Self::new(mode, lang)
    }

    pub fn tag(mut self, tag: u32) -> Self {
        self.tag = tag;
        self
    }

    pub fn flags(mut self, flags: u8) -> Self {
        self.flags = flags;
        self
    }

    pub fn prev(mut self, prev: Prev) -> Self {
        self.prev = prev;
        self
    }

    pub fn term(mut self, term: Term) -> Self {
        self.term = term;
        self
    }

    /// Counts an opening bracket.
    pub fn open(&mut self) {
        self.parens = self.parens.saturating_add(1);
    }

    pub fn close(&mut self) {
        self.parens = self.parens.saturating_sub(1);
    }

    /// Remembers up to 32 open brackets in `tag`, one bit each: 1 for braces.
    pub fn open_bracket(&mut self, brace: bool) {
        self.open();
        self.tag = self.tag << 1 | u32::from(brace);
    }

    pub fn close_bracket(&mut self) {
        self.close();
        self.tag >>= 1;
    }

    pub fn in_braces(&self) -> bool {
        self.tag & 1 == 1
    }
}

const NONE: u32 = u32::MAX;

/// Limits what a broken file can make us remember: about 3 MB.
const MAX_NODES: usize = 1 << 16;

const MAX_DEPTH: u16 = 500;

struct Node {
    frame: Frame,
    parent: u32,
    /// The nearest node, this one included, that is the base of an embedded region.
    region: u32,
    depth: u16,
}

/// All stacks seen so far as one tree: a stack is a node and its ancestors, a state is a node.
/// Equal stacks are the same node, so states compare as numbers.
pub struct Stack {
    nodes: Vec<Node>,
    index: HashMap<(u32, Frame), u32, BuildHasherDefault<FrameHasher>>,
}

impl Stack {
    pub fn new(lang: Lang) -> Self {
        let mut stack = Self {
            nodes: Vec::new(),
            index: HashMap::default(),
        };

        // A PHP file starts as HTML; the first line of a Markdown file may open front matter.
        let frame = match lang {
            Lang::Php => Frame::new(Mode::Html, lang),
            Lang::Markdown => Frame::base(lang).flags(markdown::FIRST_LINE),
            _ => Frame::base(lang),
        };
        stack.intern(NONE, frame);
        stack
    }

    fn intern(&mut self, parent: u32, frame: Frame) -> u32 {
        if let Some(&id) = self.index.get(&(parent, frame)) {
            return id;
        }

        if self.nodes.len() >= MAX_NODES {
            return 0;
        }

        let id = self.nodes.len() as u32;
        let above = self.nodes.get(parent as usize);
        let region = if frame.term != Term::None {
            id
        } else {
            above.map_or(NONE, |node| node.region)
        };
        let depth = above.map_or(0, |node| node.depth + 1);
        self.nodes.push(Node {
            frame,
            parent,
            region,
            depth,
        });
        self.index.insert((parent, frame), id);
        id
    }
}

#[derive(Default)]
struct FrameHasher(u64);

impl Hasher for FrameHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u64(byte.into());
        }
    }

    fn write_u8(&mut self, value: u8) {
        self.write_u64(value.into());
    }

    fn write_u16(&mut self, value: u16) {
        self.write_u64(value.into());
    }

    fn write_u32(&mut self, value: u32) {
        self.write_u64(value.into());
    }

    fn write_isize(&mut self, value: isize) {
        self.write_u64(value as u64);
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0.rotate_left(5) ^ value).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

const SPACE: u8 = 1;
const IDENT: u8 = 2;
const DIGIT: u8 = 4;
const DOLLAR: u8 = 8;
const DASH: u8 = 16;

/// Bytes above ASCII count as letters, so a name never ends inside a character.
const CLASS: [u8; 256] = {
    let mut table = [0; 256];
    let mut i = 0;

    while i < 256 {
        table[i] = match i as u8 {
            b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c => SPACE,
            b'0'..=b'9' => DIGIT | IDENT,
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | 0x80.. => IDENT,
            b'$' => DOLLAR,
            b'-' => DASH,
            _ => 0,
        };
        i += 1;
    }

    table
};

pub fn is_space(byte: u8) -> bool {
    CLASS[byte as usize] & SPACE != 0
}

pub fn is_digit(byte: u8) -> bool {
    CLASS[byte as usize] & DIGIT != 0
}

/// Letters, digits, `_` and everything above ASCII.
pub fn is_ident(byte: u8) -> bool {
    CLASS[byte as usize] & IDENT != 0
}

pub fn starts_ident(byte: u8) -> bool {
    CLASS[byte as usize] & (IDENT | DIGIT) == IDENT
}

/// SCREAMING_CASE with at least two characters.
pub fn is_screaming(word: &[u8]) -> bool {
    word.len() > 1
        && word[0].is_ascii_uppercase()
        && word
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
}

pub fn is_capital(word: &[u8]) -> bool {
    word.first().is_some_and(u8::is_ascii_uppercase)
}

/// Enough to recognise the closing name of a heredoc.
pub fn hash(word: &[u8]) -> u32 {
    word.iter().fold(0x811c_9dc5, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

/// Writes the lower case of a short ASCII word into `buffer`; longer words come out empty.
pub fn lower<'b>(word: &[u8], buffer: &'b mut [u8; 20]) -> &'b [u8] {
    if word.len() > buffer.len() {
        return &[];
    }

    let target = &mut buffer[..word.len()];
    target.copy_from_slice(word);
    target.make_ascii_lowercase();
    target
}

pub struct Lexer<'a> {
    line: &'a [u8],
    /// The line up to the end of the current region. Lexers never look past it.
    pub src: &'a [u8],
    pub pos: usize,
    pub top: Frame,
    parent: u32,
    stack: &'a mut Stack,
    spans: &'a mut Vec<Span>,
    /// False when only the state after the line is wanted: then no more than two spans are held.
    keep: bool,
    /// Another region started or ended, so `src` is out of date.
    region_changed: bool,
    pub root: Lang,
    pub doc_details: bool,
    /// Set when a search ran into the end of the line, so that it isn't tried again and again.
    pub no_regex: bool,
    /// The next `<?` of a PHP file, so that a line with many regions is searched only once.
    open_tag: Option<usize>,
    pub inline: markdown::Inline,
    /// A heredoc that starts on the next line.
    pub heredoc: Option<Frame>,
}

pub fn line(
    stack: &mut Stack,
    lang: Lang,
    doc_details: bool,
    state: StateId,
    line: &str,
    spans: &mut Vec<Span>,
    keep: bool,
) -> StateId {
    let id = if (state.0 as usize) < stack.nodes.len() {
        state.0
    } else {
        0
    };
    let Node { frame, parent, .. } = stack.nodes[id as usize];

    let mut lexer = Lexer {
        line: line.as_bytes(),
        src: line.as_bytes(),
        pos: 0,
        top: frame,
        parent,
        stack,
        spans,
        keep,
        region_changed: false,
        root: lang,
        doc_details,
        no_regex: false,
        open_tag: None,
        inline: Default::default(),
        heredoc: None,
    };
    lexer.run();

    if lexer.top == frame && lexer.parent == parent {
        return StateId(id);
    }

    StateId(lexer.stack.intern(lexer.parent, lexer.top))
}

impl<'a> Lexer<'a> {
    fn run(&mut self) {
        if self.root == Lang::Markdown {
            markdown::start_line(self);
        }

        while self.pos < self.line.len() {
            let terminated = self.set_region();
            self.lex_region();

            if self.pos < self.src.len() || self.region_changed {
                continue;
            }

            if terminated {
                self.pop_region();
            } else if self.pos < self.line.len() {
                self.src = self.line;
                php::open_tag(self);
            }
        }

        self.src = self.line;

        match self.top.mode {
            Mode::Python | Mode::PythonString | Mode::PythonFormat => python::end_line(self),
            Mode::Common | Mode::CommonBlock => common::end_line(self),
            Mode::Shell => {
                if let Some(frame) = self.heredoc.take() {
                    self.push(frame);
                }
            }
            _ => {}
        }
    }

    /// Finds how far the current language may read on this line. True when the region ends there.
    fn set_region(&mut self) -> bool {
        self.region_changed = false;
        let region = self.region();
        let mut end = self.line.len();

        if self.root == Lang::Php && region.is_none_or(|frame| frame.mode != Mode::Php) {
            if self.open_tag.is_none_or(|at| at < self.pos) {
                let found = php::find_open_tag(&self.line[self.pos..]);
                self.open_tag = Some(found.map_or(self.line.len(), |at| self.pos + at));
            }

            end = self.open_tag.unwrap_or(end);
        }

        let term = region.map_or(Term::None, |frame| frame.term);
        let found = find_term(term, &self.line[self.pos..end]);

        if let Some(at) = found {
            end = self.pos + at;
        }

        self.src = &self.line[..end];
        found.is_some()
    }

    /// The base frame of the innermost embedded region.
    pub fn region(&self) -> Option<Frame> {
        if self.top.term != Term::None {
            return Some(self.top);
        }

        let region = self.stack.nodes.get(self.parent as usize)?.region;
        self.stack.nodes.get(region as usize).map(|node| node.frame)
    }

    fn lex_region(&mut self) {
        let mut idle = 0;

        while self.pos < self.src.len() && !self.region_changed {
            let before = self.pos;

            match self.top.mode {
                Mode::Plain => self.to(self.src.len(), Kind::Code),
                Mode::Comment => self.comment(Kind::Comment),
                Mode::DocComment => self.comment(Kind::DocComment),
                Mode::ContinuedString => {
                    let quote = self.top.tag as u8;
                    self.pop();
                    self.string_rest(quote);
                }
                Mode::Js => js::code(self),
                Mode::JsTemplate => js::template(self),
                Mode::JsxTag => js::jsx_tag(self),
                Mode::JsxText => js::jsx_text(self),
                Mode::JsxString => js::jsx_string(self),
                Mode::Html => html::text(self),
                Mode::HtmlTag => html::tag(self),
                Mode::HtmlValue => html::value(self),
                Mode::HtmlComment => html::comment(self),
                Mode::HtmlCdata => html::cdata(self),
                Mode::Css => css::code(self),
                Mode::Php => php::code(self),
                Mode::PhpSingleQuoted => php::single_quoted(self),
                Mode::PhpString => php::string(self),
                Mode::PhpHeredoc | Mode::PhpNowdoc => php::heredoc(self),
                Mode::Go => go::code(self),
                Mode::GoRawString => go::raw_string(self),
                Mode::Rust => rust::code(self),
                Mode::RustString => rust::string(self),
                Mode::RustRawString => rust::raw_string(self),
                Mode::NestedComment => rust::comment(self),
                Mode::RustAttribute => rust::attribute(self),
                Mode::Python => python::code(self),
                Mode::PythonString => python::string(self),
                Mode::PythonFormat => python::format(self),
                Mode::Markdown | Mode::MarkdownFence => markdown::text(self),
                Mode::Json => json::code(self),
                Mode::Yaml => yaml::code(self),
                Mode::YamlBlock => yaml::block(self),
                Mode::YamlString => yaml::string(self),
                Mode::Toml => toml::code(self),
                Mode::TomlString => toml::string(self),
                Mode::Shell => shell::code(self),
                Mode::ShellSingleQuoted => shell::single_quoted(self),
                Mode::ShellString => shell::string(self),
                Mode::ShellHeredoc => shell::heredoc(self),
                Mode::Sql => sql::code(self),
                Mode::SqlString => sql::string(self),
                Mode::Common => common::code(self),
                Mode::CommonBlock => common::block(self),
                Mode::Diff => common::diff(self),
            }

            // A mode may change without reading a byte, but not for ever.
            idle = if self.pos == before { idle + 1 } else { 0 };

            if idle > 8 {
                self.char(Kind::Text);
                idle = 0;
            }
        }
    }

    /// Enters a context. The current one must have eaten what opened it.
    pub fn push(&mut self, frame: Frame) {
        self.region_changed |= frame.term != Term::None;
        let depth = self
            .stack
            .nodes
            .get(self.parent as usize)
            .map_or(0, |node| node.depth + 1);

        // Past the limit the new context replaces the current one: the nesting is wrong then,
        // but no real file goes there.
        if depth < MAX_DEPTH {
            self.parent = self.stack.intern(self.parent, self.top);
        }

        self.top = frame;
    }

    pub fn pop(&mut self) {
        self.region_changed |= self.top.term != Term::None;

        if let Some(node) = self.stack.nodes.get(self.parent as usize) {
            self.top = node.frame;
            self.parent = node.parent;
        }
    }

    /// The current context and the ones around it, from the inside out.
    pub fn frames(&self) -> impl Iterator<Item = Frame> {
        let mut parent = self.parent;

        std::iter::once(self.top).chain(std::iter::from_fn(move || {
            let node = self.stack.nodes.get(parent as usize)?;
            parent = node.parent;
            Some(node.frame)
        }))
    }

    pub fn is_root(&self) -> bool {
        self.parent == NONE
    }

    /// Leaves the innermost embedded region, also when the code in it is not complete.
    pub fn pop_region(&mut self) {
        loop {
            let base = self.top.term != Term::None;
            let last = self.is_root();
            self.pop();

            if base || last {
                break;
            }
        }
    }

    /// The byte at `index`, or 0 after the end.
    #[inline]
    pub fn at(&self, index: usize) -> u8 {
        self.src.get(index).copied().unwrap_or(0)
    }

    pub fn rest(&self) -> &'a [u8] {
        &self.src[self.pos..]
    }

    /// Gives everything up to `end` this kind.
    #[inline]
    pub fn to(&mut self, end: usize, kind: Kind) {
        let end = end.min(self.src.len());

        if end <= self.pos {
            return;
        }

        self.pos = end;

        let full = !self.keep && self.spans.len() > 1;
        let span = Span {
            end: end as u32,
            kind,
        };

        // `at_line_start` only asks whether there is none, one, or more.
        match self.spans.last_mut() {
            Some(last) if last.kind == kind => last.end = span.end,
            Some(last) if full => *last = span,
            _ => self.spans.push(span),
        }
    }

    #[inline]
    pub fn take(&mut self, count: usize, kind: Kind) {
        self.to(self.pos + count, kind);
    }

    /// Takes one character, which may be several bytes long.
    pub fn char(&mut self, kind: Kind) {
        self.to(self.char_end(self.pos), kind);
    }

    pub fn char_end(&self, index: usize) -> usize {
        let mut end = index + 1;

        while self.at(end) & 0xc0 == 0x80 {
            end += 1;
        }

        end
    }

    #[inline]
    pub fn spaces(&mut self) {
        self.to(self.skip_spaces(self.pos), Kind::Text);
    }

    #[inline]
    pub fn skip_spaces(&self, mut index: usize) -> usize {
        while is_space(self.at(index)) {
            index += 1;
        }

        index
    }

    #[inline]
    fn skip_class(&self, mut index: usize, class: u8) -> usize {
        while CLASS[self.at(index) as usize] & class != 0 {
            index += 1;
        }

        index
    }

    #[inline]
    pub fn word_end(&self, index: usize) -> usize {
        self.skip_class(index, IDENT)
    }

    /// A name that may hold `$`.
    #[inline]
    pub fn js_word_end(&self, index: usize) -> usize {
        self.skip_class(index, IDENT | DOLLAR)
    }

    /// A name that may hold `-`.
    #[inline]
    pub fn dashed_end(&self, index: usize) -> usize {
        self.skip_class(index, IDENT | DASH)
    }

    /// The next byte that is not a space.
    #[inline]
    pub fn solid(&self, index: usize) -> u8 {
        self.at(self.skip_spaces(index))
    }

    pub fn starts_with(&self, index: usize, text: &[u8]) -> bool {
        self.src.get(index..).is_some_and(|rest| rest.starts_with(text))
    }

    /// Nothing but spaces came before on this line.
    #[inline]
    pub fn at_line_start(&self) -> bool {
        match self.spans.as_slice() {
            [] => true,
            [first] => first.kind == Kind::Text,
            _ => false,
        }
    }

    pub fn number(&mut self) {
        let hex = self.at(self.pos) == b'0' && matches!(self.at(self.pos + 1) | 0x20, b'x' | b'b' | b'o');
        let mut end = self.pos + 1;

        loop {
            let byte = self.at(end);
            let exponent = !hex && matches!(byte, b'+' | b'-') && matches!(self.at(end - 1), b'e' | b'E');

            if is_ident(byte) || byte == b'.' && is_digit(self.at(end + 1)) || exponent {
                end += 1;
            } else {
                break;
            }
        }

        self.to(end, Kind::Number);
    }

    pub fn line_comment(&mut self) {
        self.to(self.src.len(), Kind::Comment);
    }

    /// Starts `/*` or `/**`, with the position on the slash.
    pub fn open_comment(&mut self, lang: Lang) {
        let doc = self.at(self.pos + 2) == b'*' && self.at(self.pos + 3) != b'/';
        let (mode, kind) = if doc {
            (Mode::DocComment, Kind::DocComment)
        } else {
            (Mode::Comment, Kind::Comment)
        };
        self.take(2, kind);
        self.push(Frame::new(mode, lang));
    }

    fn comment(&mut self, kind: Kind) {
        let rest = self.rest();
        let close = memchr_iter(b'/', rest).find(|&at| at > 0 && rest[at - 1] == b'*');
        let end = close.map_or(self.src.len(), |at| self.pos + at + 1);

        if kind == Kind::DocComment && self.doc_details {
            self.doc_text(end);
        }

        self.to(end, kind);

        if close.is_some() {
            self.pop();
        }
    }

    /// `@param {Type} name` in JSDoc and `@param Type $name` in phpdoc.
    fn doc_text(&mut self, end: usize) {
        let Some(at) = memchr(b'@', &self.src[self.pos..end]) else {
            return;
        };
        let tag = self.pos + at;
        let before = &self.src[self.pos..tag];

        if !before
            .iter()
            .all(|b| is_space(*b) || matches!(b, b'*' | b'{' | b'/'))
            || !self.at(tag + 1).is_ascii_lowercase()
        {
            return;
        }

        self.to(tag, Kind::DocComment);
        let name_end = self.dashed_end(tag + 1);
        let name = &self.src[tag + 1..name_end];
        self.to(name_end, Kind::Keyword);

        let typed = matches!(
            name,
            b"param" | b"return" | b"returns" | b"var" | b"type" | b"typedef" | b"throws" | b"property"
        );

        if !typed {
            return;
        }

        self.to(self.skip_spaces(self.pos).min(end), Kind::DocComment);

        if self.at(self.pos) == b'{' {
            if let Some(close) = memchr(b'}', &self.src[self.pos..end]) {
                self.to(self.pos + close + 1, Kind::Type);
            }
        } else if self.top.lang == Lang::Php && self.at(self.pos) != b'$' {
            let mut type_end = self.pos;

            while type_end < end && !is_space(self.at(type_end)) && self.at(type_end) != b'*' {
                type_end += 1;
            }

            self.to(type_end, Kind::Type);
        }

        self.to(self.skip_spaces(self.pos).min(end), Kind::DocComment);

        if matches!(name, b"param" | b"property" | b"var") {
            let dollar = usize::from(self.at(self.pos) == b'$');
            self.to(self.js_word_end(self.pos + dollar).min(end), Kind::Variable);
        }
    }

    /// A one-line string with backslash escapes, with the position on the opening quote.
    pub fn quoted(&mut self) {
        let quote = self.at(self.pos);
        self.take(1, Kind::String);
        self.string_rest(quote);
    }

    fn string_rest(&mut self, quote: u8) {
        loop {
            let Some(at) = memchr2(quote, b'\\', self.rest()) else {
                self.to(self.src.len(), Kind::String);
                return;
            };

            self.take(at, Kind::String);

            if self.at(self.pos) == quote {
                self.take(1, Kind::String);
                return;
            }

            if self.pos + 1 == self.line.len() {
                self.take(1, Kind::Escape);
                self.push(Frame::new(Mode::ContinuedString, self.top.lang).tag(quote.into()));
                return;
            }

            self.escape();
        }
    }

    /// Reads one escape, with the position on the backslash.
    pub fn escape(&mut self) {
        let start = self.pos;
        let is_hex = |byte: u8| byte.is_ascii_hexdigit();

        let digits = match self.at(start + 1) {
            b'u' | b'x' if self.at(start + 2) == b'{' => {
                let mut end = start + 3;

                while is_hex(self.at(end)) {
                    end += 1;
                }

                self.to(end + usize::from(self.at(end) == b'}'), Kind::Escape);
                return;
            }
            byte if matches!(self.top.lang, Lang::Css | Lang::Scss) && is_hex(byte) => 6,
            b'x' => 2,
            b'u' => 4,
            b'U' => 8,
            _ => {
                self.take(1, Kind::Escape);

                if self.pos < self.src.len() {
                    self.char(Kind::Escape);
                }

                return;
            }
        };

        let first = start + if digits == 6 { 1 } else { 2 };
        let mut end = first;

        while end < first + digits && is_hex(self.at(end)) {
            end += 1;
        }

        self.to(end, Kind::Escape);
    }
}

fn find_term(term: Term, text: &[u8]) -> Option<usize> {
    match term {
        Term::None | Term::Fence | Term::Php | Term::Arguments => None,
        Term::Script => find_closing_tag(b"script", text),
        Term::Style => find_closing_tag(b"style", text),
        Term::DoubleQuote => memchr(b'"', text),
        Term::SingleQuote => memchr(b'\'', text),
        Term::Mustache => find(b"}}", text),
        Term::Bang => find(b"!!}", text),
        Term::EndPhp => find(b"@endphp", text),
    }
}

/// `memmem` pays off only on longer texts than one line of a template.
fn find(needle: &[u8], text: &[u8]) -> Option<usize> {
    memchr_iter(needle[0], text).find(|&at| text[at..].starts_with(needle))
}

fn find_closing_tag(name: &[u8], text: &[u8]) -> Option<usize> {
    memchr_iter(b'<', text).find(|&at| {
        let rest = &text[at + 1..];
        // `</scripture>` ends no script.
        let ends = matches!(rest.get(name.len() + 1), None | Some(b'>' | b'/' | b' ' | b'\t'));

        rest.first() == Some(&b'/')
            && ends
            && rest
                .get(1..=name.len())
                .is_some_and(|found| found.eq_ignore_ascii_case(name))
    })
}
