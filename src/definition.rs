//! Go to definition without a language server: definitions are read from the token stream,
//! imports are followed to their file, and the project is scanned only when that is not enough.

mod css;
mod go;
mod js;
mod json;
mod parsed;
mod php;
mod project;
mod python;
mod resolve;
mod rust;
mod scan;
mod search;
mod source;
mod tokens;

use crate::syntax::{Lang, is_ident};
use project::Project;
use source::Source;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefKind {
    Function,
    Method,
    Type,
    Constant,
    Variable,
    Heading,
    Selector,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Def {
    /// Byte range of the name in the text.
    pub name: Range<usize>,
    /// Zero-based line.
    pub line: usize,
    pub kind: DefKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    /// Zero-based line and byte column.
    pub line: usize,
    pub column: usize,
    pub kind: DefKind,
    /// The trimmed source line, for a list of candidates.
    pub preview: String,
}

/// All definitions in a file, in order. Also feeds the "go to symbol" list.
/// Variables inside functions are left out.
pub fn outline(lang: Lang, text: &str) -> Vec<Def> {
    Source::new(Path::new(""), lang, text.to_owned()).parsed.outline()
}

/// The byte range of the name at `offset` (`$name` in PHP, `foo-bar` in CSS), or None.
pub fn word_at(lang: Lang, text: &str, offset: usize) -> Option<Range<usize>> {
    let offset = text.floor_char_boundary(offset);
    let bytes = text.as_bytes();
    let dashes = matches!(lang, Lang::Css | Lang::Scss | Lang::Html | Lang::Vue);
    let dollars = !matches!(lang, Lang::Go | Lang::Rust | Lang::Python);

    let part = |index: usize| {
        let byte = bytes[index];
        is_ident(byte) || byte == b'$' && dollars || byte == b'-' && dashes
    };

    // A click after the last letter still means the word.
    let inside = offset < bytes.len() && part(offset);
    let mut start = if inside || offset == 0 { offset } else { offset - 1 };
    let mut end = start;

    if start >= bytes.len() || !part(start) {
        return None;
    }

    while start > 0 && part(start - 1) {
        // `$a$b` in a PHP string are two names.
        if lang == Lang::Php && bytes[start] == b'$' {
            break;
        }

        start -= 1;
    }

    while end < bytes.len() && part(end) && (end == start || lang != Lang::Php || bytes[end] != b'$') {
        end += 1;
    }

    // `a -b`: a dash belongs to a name only when it starts a custom property or stands inside.
    while end > start && bytes[end - 1] == b'-' {
        end -= 1;
    }

    if !text[start..end].starts_with("--") {
        while start < end && bytes[start] == b'-' {
            start += 1;
        }
    }

    let word = &text[start..end];
    (word.bytes().any(is_ident) && !word.starts_with(|c: char| c.is_ascii_digit())).then_some(start..end)
}

/// Finds where the name at `offset` is defined. The best candidate comes first; one result means
/// "jump", several mean "let the user pick". `text` is the unsaved content of `path`.
pub fn find(
    root: Option<&Path>,
    path: &Path,
    lang: Lang,
    text: &str,
    offset: usize,
    cancel: &AtomicBool,
) -> Vec<Location> {
    let source = Source::new(path, lang, text.to_owned());
    let project = Project::new(root, path, cancel);
    search::Search {
        root,
        project: &project,
        source: &source,
        cancel,
    }
    .find(text.floor_char_boundary(offset))
}
