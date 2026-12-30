//! The words and signs of a file without its comments, read from the highlighter.

use crate::syntax::{Highlighter, Kind, Lang, StateId};
use std::ops::Range;

/// Bigger files are data, not code.
const MAX_LEN: usize = 32 << 20;

#[derive(Clone, Copy, Debug)]
pub struct Token {
    pub start: u32,
    pub end: u32,
    pub line: u32,
    pub kind: Kind,
    /// In Python the line of this token goes on from the one before, so it starts no statement.
    pub goes_on: bool,
}

/// Lexes the text. Signs come one byte at a time; a string, a name or a heading is one token.
pub fn read(lang: Lang, text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();

    if text.len() > MAX_LEN {
        return tokens;
    }

    let mut highlighter = Highlighter::without_doc_details(lang);
    let mut state = StateId(0);
    let mut spans = Vec::new();
    let mut offset = 0;
    let mut backslash = false;

    for (number, full) in text.split('\n').enumerate() {
        let line = full.strip_suffix('\r').unwrap_or(full);
        // Only a lexed piece of the line tells whether a string is open where it starts.
        let goes_on = lang == Lang::Python
            && (backslash || {
                highlighter.line(state, "x", &mut spans);
                let kind = spans.first().map(|span| span.kind);
                matches!(kind, Some(Kind::String | Kind::DocComment | Kind::Escape))
            });
        state = highlighter.line(state, line, &mut spans);
        backslash = line.ends_with('\\') && spans.last().is_some_and(|span| span.kind != Kind::Comment);
        let first = tokens.len();
        let mut start = 0;

        for span in &spans {
            let end = span.end as usize;
            push(&mut tokens, line, start..end, offset, number, span.kind);
            start = end;
        }

        for token in &mut tokens[first..] {
            token.goes_on = goes_on;
        }

        offset += full.len() + 1;
    }

    tokens
}

fn push(tokens: &mut Vec<Token>, line: &str, range: Range<usize>, offset: usize, number: usize, kind: Kind) {
    let mut add = |start: usize, end: usize| {
        tokens.push(Token {
            start: (offset + start) as u32,
            end: (offset + end) as u32,
            line: number as u32,
            kind,
            goes_on: false,
        });
    };

    match kind {
        Kind::Text | Kind::Comment | Kind::DocComment | Kind::Escape | Kind::Code => {}
        Kind::Strong | Kind::Emphasis | Kind::Link => {}
        Kind::Punctuation | Kind::Operator => {
            for (at, byte) in line.as_bytes()[range.clone()].iter().enumerate() {
                if byte.is_ascii() {
                    add(range.start + at, range.start + at + 1);
                }
            }
        }
        _ => add(range.start, range.end),
    }
}
