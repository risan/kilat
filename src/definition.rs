//! Go to definition without a language server: definitions are read from the token stream,
//! imports are followed to their file, and the project is scanned only when that is not enough.

use crate::syntax::Lang;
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
pub fn outline(_lang: Lang, _text: &str) -> Vec<Def> {
    todo!()
}

/// The byte range of the name at `offset` (`$name` in PHP, `foo-bar` in CSS), or None.
pub fn word_at(_lang: Lang, _text: &str, _offset: usize) -> Option<Range<usize>> {
    todo!()
}

/// Finds where the name at `offset` is defined. The best candidate comes first; one result means
/// "jump", several mean "let the user pick". `text` is the unsaved content of `path`.
pub fn find(
    _root: Option<&Path>,
    _path: &Path,
    _lang: Lang,
    _text: &str,
    _offset: usize,
    _cancel: &AtomicBool,
) -> Vec<Location> {
    todo!()
}
