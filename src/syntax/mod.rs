//! Syntax highlighting, one line at a time.
//!
//! A lexer keeps a stack of contexts (inside a template string, a `<script>` tag, ...).
//! The stack at the end of a line is interned, so a line costs four bytes to remember
//! and an edit re-lexes only until the state is the same again.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    Plain,
    JavaScript,
    Jsx,
    TypeScript,
    Tsx,
    Php,
    Go,
    Rust,
    Python,
    Html,
    Vue,
    Css,
    Scss,
    Markdown,
    Json,
    Yaml,
    Toml,
    Shell,
    Sql,
    Xml,
}

impl Lang {
    /// Picks the language from the file name; `first_line` helps with files that have a `#!` line.
    pub fn detect(_path: &Path, _first_line: &str) -> Lang {
        todo!()
    }

    /// The name for the status bar, such as "TypeScript".
    pub fn name(self) -> &'static str {
        todo!()
    }

    /// Line comment prefix, or None. HTML, Vue, CSS, Markdown and XML have only block comments.
    pub fn line_comment(self) -> Option<&'static str> {
        todo!()
    }

    /// Block comment delimiters.
    pub fn block_comment(self) -> Option<(&'static str, &'static str)> {
        todo!()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Kind {
    Text,
    Comment,
    DocComment,
    Keyword,
    String,
    /// Escapes in strings and regular expression literals.
    Escape,
    Number,
    /// true, null, nil, SCREAMING_CASE.
    Constant,
    /// Classes, interfaces, structs, built-in types.
    Type,
    /// A function or method where it is defined or called; also macros.
    Function,
    /// `.name` and object keys.
    Property,
    Variable,
    /// this, self, $this, super.
    SpecialVariable,
    Operator,
    Punctuation,
    /// HTML and JSX element names, CSS element selectors.
    Tag,
    /// HTML and JSX attribute names, CSS class and id selectors, decorators, Rust attributes.
    Attribute,
    Heading,
    Strong,
    Emphasis,
    Link,
    /// Inline code in Markdown.
    Code,
}

/// Spans cover the line from byte 0 without gaps: each starts where the previous one ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub end: u32,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct StateId(pub u32);

pub struct Highlighter {
    lang: Lang,
}

impl Highlighter {
    pub fn new(lang: Lang) -> Self {
        Self { lang }
    }

    pub fn lang(&self) -> Lang {
        self.lang
    }

    /// Lexes one line (without its line ending) that starts in `state`. Replaces the content of
    /// `spans` and returns the state for the next line. The first line starts in `StateId(0)`.
    pub fn line(&mut self, _state: StateId, _line: &str, _spans: &mut Vec<Span>) -> StateId {
        todo!()
    }
}
