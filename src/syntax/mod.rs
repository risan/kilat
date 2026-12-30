//! Syntax highlighting, one line at a time.
//!
//! A lexer keeps a stack of contexts (inside a template string, a `<script>` tag, ...).
//! The stack at the end of a line is interned, so a line costs four bytes to remember
//! and an edit re-lexes only until the state is the same again.

mod common;
mod css;
mod detect;
mod go;
mod html;
mod js;
mod json;
mod lexer;
mod markdown;
mod php;
mod python;
mod rust;
mod shell;
mod sql;
mod toml;
mod yaml;

pub(crate) use lexer::is_ident;

use lexer::Stack;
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
    C,
    Cpp,
    CSharp,
    Java,
    Kotlin,
    Swift,
    Dart,
    Ruby,
    Lua,
    PowerShell,
    Batch,
    Dockerfile,
    Terraform,
    Diff,
}

impl Lang {
    pub const ALL: [Lang; 34] = [
        Lang::Plain,
        Lang::JavaScript,
        Lang::Jsx,
        Lang::TypeScript,
        Lang::Tsx,
        Lang::Php,
        Lang::Go,
        Lang::Rust,
        Lang::Python,
        Lang::Html,
        Lang::Vue,
        Lang::Css,
        Lang::Scss,
        Lang::Markdown,
        Lang::Json,
        Lang::Yaml,
        Lang::Toml,
        Lang::Shell,
        Lang::Sql,
        Lang::Xml,
        Lang::C,
        Lang::Cpp,
        Lang::CSharp,
        Lang::Java,
        Lang::Kotlin,
        Lang::Swift,
        Lang::Dart,
        Lang::Ruby,
        Lang::Lua,
        Lang::PowerShell,
        Lang::Batch,
        Lang::Dockerfile,
        Lang::Terraform,
        Lang::Diff,
    ];

    /// Picks the language from the file name; `first_line` helps with files that have a `#!` line.
    pub fn detect(path: &Path, first_line: &str) -> Lang {
        detect::detect(path, first_line)
    }

    /// The name for the status bar, such as "TypeScript".
    pub fn name(self) -> &'static str {
        match self {
            Lang::Plain => "Plain Text",
            Lang::JavaScript => "JavaScript",
            Lang::Jsx => "JSX",
            Lang::TypeScript => "TypeScript",
            Lang::Tsx => "TSX",
            Lang::Php => "PHP",
            Lang::Go => "Go",
            Lang::Rust => "Rust",
            Lang::Python => "Python",
            Lang::Html => "HTML",
            Lang::Vue => "Vue",
            Lang::Css => "CSS",
            Lang::Scss => "SCSS",
            Lang::Markdown => "Markdown",
            Lang::Json => "JSON",
            Lang::Yaml => "YAML",
            Lang::Toml => "TOML",
            Lang::Shell => "Shell",
            Lang::Sql => "SQL",
            Lang::Xml => "XML",
            Lang::C => "C",
            Lang::Cpp => "C++",
            Lang::CSharp => "C#",
            Lang::Java => "Java",
            Lang::Kotlin => "Kotlin",
            Lang::Swift => "Swift",
            Lang::Dart => "Dart",
            Lang::Ruby => "Ruby",
            Lang::Lua => "Lua",
            Lang::PowerShell => "PowerShell",
            Lang::Batch => "Batch",
            Lang::Dockerfile => "Dockerfile",
            Lang::Terraform => "Terraform",
            Lang::Diff => "Diff",
        }
    }

    /// Line comment prefix, or None. HTML, Vue, CSS, Markdown and XML have only block comments.
    pub fn line_comment(self) -> Option<&'static str> {
        match self {
            Lang::JavaScript | Lang::Jsx | Lang::TypeScript | Lang::Tsx => Some("//"),
            Lang::Php | Lang::Go | Lang::Rust | Lang::Scss | Lang::Json => Some("//"),
            Lang::Python | Lang::Yaml | Lang::Toml | Lang::Shell => Some("#"),
            Lang::Sql => Some("--"),
            Lang::Plain | Lang::Html | Lang::Vue | Lang::Css | Lang::Markdown | Lang::Xml | Lang::Diff => {
                None
            }
            _ => common::line_comment(self),
        }
    }

    /// Block comment delimiters.
    pub fn block_comment(self) -> Option<(&'static str, &'static str)> {
        match self {
            Lang::JavaScript | Lang::Jsx | Lang::TypeScript | Lang::Tsx => Some(("/*", "*/")),
            Lang::Php | Lang::Go | Lang::Rust | Lang::Css | Lang::Scss | Lang::Json | Lang::Sql => {
                Some(("/*", "*/"))
            }
            Lang::Html | Lang::Vue | Lang::Markdown | Lang::Xml => Some(("<!--", "-->")),
            Lang::Plain | Lang::Python | Lang::Yaml | Lang::Toml | Lang::Shell | Lang::Diff => None,
            _ => common::block_comment(self),
        }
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
    stack: Stack,
    doc_details: bool,
}

impl Highlighter {
    pub fn new(lang: Lang) -> Self {
        Self {
            lang,
            stack: Stack::new(lang),
            doc_details: true,
        }
    }

    /// Doc comments come out as one kind, so that a reader of the spans can skip them.
    pub(crate) fn without_doc_details(lang: Lang) -> Self {
        Self {
            doc_details: false,
            ..Self::new(lang)
        }
    }

    pub fn lang(&self) -> Lang {
        self.lang
    }

    /// Lexes one line (without its line ending) that starts in `state`. Replaces the content of
    /// `spans` and returns the state for the next line. The first line starts in `StateId(0)`.
    pub fn line(&mut self, state: StateId, line: &str, spans: &mut Vec<Span>) -> StateId {
        spans.clear();
        self.lex(state, line, spans, true)
    }

    /// The same state as from `line`, for a line that is too long to colour: the time is linear in
    /// the length, and the memory that it takes does not grow with it.
    pub fn state_after(&mut self, state: StateId, line: &str) -> StateId {
        self.lex(state, line, &mut Vec::new(), false)
    }

    fn lex(&mut self, state: StateId, line: &str, spans: &mut Vec<Span>, keep: bool) -> StateId {
        if self.lang == Lang::Plain {
            if keep && !line.is_empty() {
                spans.push(Span {
                    end: line.len() as u32,
                    kind: Kind::Text,
                });
            }

            return StateId(0);
        }

        lexer::line(
            &mut self.stack,
            self.lang,
            self.doc_details,
            state,
            line,
            spans,
            keep,
        )
    }
}
