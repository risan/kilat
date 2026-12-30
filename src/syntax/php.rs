//! PHP code. The HTML around it is the work of `html`.

use super::lexer::{
    Frame, Lexer, Mode, Prev, Term, hash, is_capital, is_digit, is_screaming, is_space, lower, starts_ident,
};
use super::{Kind, Lang};
use memchr::{memchr_iter, memchr2, memchr3};

/// `{$x}` in a string: the matching brace ends the frame.
const HOLE: u8 = 1;

/// Finds `<?php`, `<?=` or a short `<?`, but not `<?xml`.
pub fn find_open_tag(text: &[u8]) -> Option<usize> {
    memchr_iter(b'?', text)
        .find(|&at| at > 0 && text[at - 1] == b'<' && open_tag_len(&text[at - 1..]) > 0)
        .map(|at| at - 1)
}

fn open_tag_len(text: &[u8]) -> usize {
    match text.get(2..) {
        Some([b'=', ..]) => 3,
        Some([]) => 2,
        Some([byte, ..]) if is_space(*byte) => 2,
        Some(rest)
            if rest
                .get(..3)
                .is_some_and(|name| name.eq_ignore_ascii_case(b"php")) =>
        {
            5
        }
        _ => 0,
    }
}

pub fn open_tag(lx: &mut Lexer) {
    lx.take(open_tag_len(lx.rest()).max(1), Kind::Tag);
    lx.push(Frame::base(Lang::Php).term(Term::Php));
}

/// `?>` goes back to the HTML, unless the code is a Markdown fence or a Blade expression.
fn close_tag(lx: &mut Lexer) {
    lx.take(2, Kind::Tag);
    lx.top.prev = Prev::Start;

    if lx.region().is_some_and(|frame| frame.term == Term::Php) {
        lx.pop_region();
    }
}

pub fn code(lx: &mut Lexer) {
    let byte = lx.at(lx.pos);
    let next = lx.at(lx.pos + 1);

    match byte {
        _ if is_space(byte) => lx.spaces(),
        _ if starts_ident(byte) || byte == b'\\' => word(lx),
        _ if is_digit(byte) => {
            lx.top.prev = Prev::Value;
            lx.number();
        }
        b'$' => variable(lx),
        b'\'' => {
            lx.top.prev = Prev::Value;
            lx.take(1, Kind::String);
            lx.push(Frame::new(Mode::PhpSingleQuoted, Lang::Php));
        }
        b'"' | b'`' => {
            lx.top.prev = Prev::Value;
            lx.take(1, Kind::String);
            lx.push(Frame::new(Mode::PhpString, Lang::Php).tag(byte.into()));
        }
        b'?' if next == b'>' => close_tag(lx),
        b'#' if next == b'[' => {
            lx.top.open();
            lx.top.prev = Prev::Attribute;
            lx.take(2, Kind::Attribute);
        }
        b'#' => line_comment(lx),
        b'/' if next == b'/' => line_comment(lx),
        b'/' if next == b'*' => lx.open_comment(Lang::Php),
        b'<' if lx.starts_with(lx.pos, b"<<<") => open_heredoc(lx),
        b'<' if open_tag_len(lx.rest()) > 2 => lx.take(open_tag_len(lx.rest()), Kind::Tag),
        b'-' if next == b'>' => {
            lx.top.prev = Prev::Dot;
            lx.take(2, Kind::Operator);
        }
        b'?' if next == b'-' && lx.at(lx.pos + 2) == b'>' => {
            lx.top.prev = Prev::Dot;
            lx.take(3, Kind::Operator);
        }
        b':' if next == b':' => {
            lx.top.prev = Prev::Path;
            lx.take(2, Kind::Operator);
        }
        b'{' => {
            // The arms of `match` and the like: only holes need to count their braces.
            if lx.top.flags & HOLE != 0 {
                lx.top.open();
            }

            lx.top.prev = Prev::Start;
            lx.top.ternary = 0;
            lx.take(1, Kind::Punctuation);
        }
        b'}' => {
            lx.take(1, Kind::Punctuation);
            lx.top.prev = Prev::Start;

            if lx.top.flags & HOLE != 0 {
                if lx.top.parens == 0 {
                    lx.pop();
                } else {
                    lx.top.close();
                }
            }
        }
        b'(' | b'[' => {
            lx.top.open();
            lx.top.prev = Prev::Op;
            lx.take(1, Kind::Punctuation);
        }
        b')' | b']' => {
            lx.top.close();
            lx.top.prev = Prev::Value;
            lx.take(1, Kind::Punctuation);

            if lx.top.term == Term::Arguments && lx.top.parens == 0 {
                lx.pop();
            }
        }
        b';' => {
            lx.top.prev = Prev::Start;
            lx.top.ternary = 0;
            lx.take(1, Kind::Punctuation);
        }
        b',' => {
            // `const A = 1, B = 2` is rare, `#[One, Two]` is not.
            lx.top.prev = if lx.top.prev == Prev::Attribute {
                Prev::Attribute
            } else {
                Prev::Op
            };
            lx.take(1, Kind::Punctuation);
        }
        b':' => {
            let kind = if lx.top.ternary > 0 {
                Kind::Operator
            } else {
                Kind::Punctuation
            };
            lx.top.ternary = lx.top.ternary.saturating_sub(1);
            lx.top.prev = Prev::Op;
            lx.take(1, kind);
        }
        b'?' => {
            // `?Type` is a nullable type and `?:`, `??` have no colon to wait for.
            if is_space(next) {
                lx.top.ternary = lx.top.ternary.saturating_add(1);
            }

            lx.top.prev = Prev::Op;
            lx.take(if matches!(next, b'?' | b':') { 2 } else { 1 }, Kind::Operator);
        }
        b'=' if next == b'>' => {
            lx.top.prev = Prev::Op;
            lx.take(2, Kind::Operator);
        }
        b'=' | b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^' | b'!' | b'~' | b'<' | b'>' | b'.'
        | b'@' => {
            lx.top.prev = Prev::Op;
            lx.take(1, Kind::Operator);
        }
        _ => lx.char(Kind::Text),
    }
}

/// `// text ?> html`: the closing tag also ends a line comment.
fn line_comment(lx: &mut Lexer) {
    let rest = lx.rest();
    let close = memchr_iter(b'?', rest).find(|&at| rest.get(at + 1) == Some(&b'>'));
    lx.take(close.unwrap_or(rest.len()), Kind::Comment);
}

fn variable(lx: &mut Lexer) {
    let end = lx.word_end(lx.pos + 1);

    if end == lx.pos + 1 {
        lx.take(1, Kind::Operator);
        return;
    }

    let kind = variable_kind(&lx.src[lx.pos..end]);
    lx.to(end, kind);
    lx.top.prev = Prev::Value;
}

fn variable_kind(name: &[u8]) -> Kind {
    if name == b"$this" {
        Kind::SpecialVariable
    } else {
        Kind::Variable
    }
}

fn word(lx: &mut Lexer) {
    if lx.at(lx.pos) == b'\\' {
        lx.take(1, Kind::Punctuation);
        return;
    }

    let start = lx.pos;
    let end = lx.word_end(start);
    let word = &lx.src[start..end];
    let next_at = lx.skip_spaces(end);
    let next = lx.at(next_at);
    let prev = lx.top.prev;
    lx.top.prev = Prev::Value;

    // A segment of a namespace keeps what the whole name is.
    if lx.at(end) == b'\\' {
        let relative = word.eq_ignore_ascii_case(b"namespace");
        lx.to(end, if relative { Kind::Keyword } else { Kind::Type });
        lx.top.prev = prev;
        return;
    }

    let path_next = next == b':' && lx.at(next_at + 1) == b':';
    let member = matches!(prev, Prev::Dot | Prev::Path);

    if member {
        let kind = match next {
            b'(' => Kind::Function,
            _ if prev == Prev::Path && word == b"class" => Kind::Keyword,
            _ if prev == Prev::Path => Kind::Constant,
            _ => Kind::Property,
        };
        lx.to(end, kind);
        return;
    }

    let mut buffer = [0; 20];
    let lowered = lower(word, &mut buffer);

    // `const DEFAULT = 1` and `function list()` may use reserved words.
    let kind = match prev {
        Prev::Func => Kind::Function,
        Prev::Const if next == b'=' => Kind::Constant,
        Prev::Attribute => {
            lx.top.prev = Prev::Attribute;
            Kind::Attribute
        }
        Prev::Case if !path_next && keyword(lowered).is_none() => Kind::Constant,
        // A named argument: `foo(name: 1)`.
        _ if next == b':' && !path_next && lx.top.parens > 0 && lx.top.ternary == 0 => Kind::Property,
        _ if keyword(lowered).is_some() && !(next == b'(' && matches!(lowered, b"enum" | b"from")) => {
            lx.top.prev = keyword(lowered).unwrap_or(Prev::Value);
            Kind::Keyword
        }
        _ if matches!(lowered, b"true" | b"false" | b"null") => Kind::Constant,
        _ if matches!(lowered, b"self" | b"static" | b"parent") => {
            if lowered == b"static" && !path_next && next != b'(' {
                lx.top.prev = Prev::Start;
                Kind::Keyword
            } else {
                Kind::SpecialVariable
            }
        }
        Prev::Type => Kind::Type,
        _ if next == b'(' => Kind::Function,
        _ if path_next || is_builtin_type(lowered) => Kind::Type,
        _ if is_screaming(word) => Kind::Constant,
        _ if is_capital(word) => Kind::Type,
        _ => Kind::Constant,
    };

    // `const string NAME = ...` still waits for the name.
    if prev == Prev::Const && kind != Kind::Constant {
        lx.top.prev = Prev::Const;
    }

    lx.to(end, kind);
}

/// Expects lower case, because PHP does not care about the case of keywords.
fn keyword(word: &[u8]) -> Option<Prev> {
    let after = match word {
        b"if" | b"else" | b"elseif" | b"for" | b"foreach" | b"while" | b"do" | b"switch" | b"match"
        | b"break" | b"continue" | b"try" | b"catch" | b"finally" | b"endif" | b"endfor" | b"endforeach"
        | b"endwhile" | b"endswitch" | b"declare" | b"enddeclare" | b"public" | b"private" | b"protected"
        | b"abstract" | b"final" | b"readonly" | b"var" | b"global" | b"goto" => Prev::Start,
        b"return" | b"echo" | b"print" | b"throw" | b"yield" | b"from" | b"include" | b"include_once"
        | b"require" | b"require_once" | b"clone" | b"and" | b"or" | b"xor" | b"as" | b"use" | b"default"
        | b"isset" | b"unset" | b"empty" | b"exit" | b"die" | b"list" => Prev::Op,
        b"function" | b"fn" => Prev::Func,
        b"class" | b"interface" | b"trait" | b"enum" | b"extends" | b"implements" | b"new"
        | b"instanceof" | b"insteadof" | b"namespace" => Prev::Type,
        b"const" => Prev::Const,
        b"case" => Prev::Case,
        _ => return None,
    };

    Some(after)
}

fn is_builtin_type(word: &[u8]) -> bool {
    matches!(
        word,
        b"int"
            | b"float"
            | b"string"
            | b"bool"
            | b"array"
            | b"object"
            | b"mixed"
            | b"void"
            | b"never"
            | b"iterable"
            | b"callable"
    )
}

pub fn single_quoted(lx: &mut Lexer) {
    let Some(at) = memchr2(b'\'', b'\\', lx.rest()) else {
        lx.to(lx.src.len(), Kind::String);
        return;
    };

    lx.take(at, Kind::String);

    if lx.at(lx.pos) == b'\'' {
        lx.take(1, Kind::String);
        lx.pop();
    } else if matches!(lx.at(lx.pos + 1), b'\'' | b'\\') {
        lx.take(2, Kind::Escape);
    } else {
        lx.take(1, Kind::String);
    }
}

pub fn string(lx: &mut Lexer) {
    let quote = lx.top.tag as u8;
    let rest = lx.rest();
    let special = |byte: &u8| *byte == quote || matches!(*byte, b'\\' | b'$' | b'{');
    lx.take(rest.iter().position(special).unwrap_or(rest.len()), Kind::String);

    if lx.pos == lx.src.len() {
        return;
    }

    if lx.at(lx.pos) == quote {
        lx.take(1, Kind::String);
        lx.pop();
    } else {
        interpolation(lx);
    }
}

/// An escape, `$name`, `{$...}` or `${...}`, or one plain byte.
fn interpolation(lx: &mut Lexer) {
    let next = lx.at(lx.pos + 1);

    match lx.at(lx.pos) {
        b'\\' => lx.escape(),
        b'$' if starts_ident(next) => {
            let end = lx.word_end(lx.pos + 1);
            let kind = variable_kind(&lx.src[lx.pos..end]);
            lx.to(end, kind);

            if lx.starts_with(end, b"->") && starts_ident(lx.at(end + 2)) {
                lx.take(2, Kind::Operator);
                lx.to(lx.word_end(lx.pos), Kind::Property);
            } else if lx.at(end) == b'[' {
                simple_index(lx);
            }
        }
        b'{' if next == b'$' => {
            lx.take(1, Kind::Punctuation);
            lx.push(Frame::base(Lang::Php).flags(HOLE));
        }
        b'$' if next == b'{' => {
            lx.take(2, Kind::Punctuation);
            lx.to(lx.word_end(lx.pos), Kind::Variable);
            lx.push(Frame::base(Lang::Php).flags(HOLE));
        }
        _ => lx.take(1, Kind::String),
    }
}

/// `[0]`, `[key]` or `[$name]` right after a variable in a string.
fn simple_index(lx: &mut Lexer) {
    let start = lx.pos + 1;
    let digits = usize::from(lx.at(start) == b'-');
    let dollar = usize::from(lx.at(start) == b'$');
    let end = lx.word_end(start + digits + dollar);

    if lx.at(end) != b']' {
        return;
    }

    let kind = match lx.at(start) {
        b'$' => Kind::Variable,
        byte if is_digit(byte) || byte == b'-' => Kind::Number,
        _ => Kind::String,
    };
    lx.take(1, Kind::Punctuation);
    lx.to(end, kind);
    lx.take(1, Kind::Punctuation);
}

/// `<<<NAME`, `<<<"NAME"` or `<<<'NAME'`.
fn open_heredoc(lx: &mut Lexer) {
    let quote_at = lx.skip_spaces(lx.pos + 3);
    let quote = lx.at(quote_at);
    let start = quote_at + usize::from(matches!(quote, b'"' | b'\''));
    let end = lx.word_end(start);

    if end == start {
        lx.take(3, Kind::Operator);
        return;
    }

    let mode = if quote == b'\'' {
        Mode::PhpNowdoc
    } else {
        Mode::PhpHeredoc
    };
    let name = hash(&lx.src[start..end]);
    lx.top.prev = Prev::Value;
    lx.to(lx.src.len(), Kind::String);
    lx.push(Frame::new(mode, Lang::Php).tag(name));
}

pub fn heredoc(lx: &mut Lexer) {
    if lx.at_line_start() {
        let start = lx.skip_spaces(lx.pos);
        let end = lx.word_end(start);

        if end > start && hash(&lx.src[start..end]) == lx.top.tag {
            lx.to(start, Kind::Text);
            lx.to(end, Kind::String);
            lx.pop();
            return;
        }
    }

    if lx.top.mode == Mode::PhpNowdoc {
        lx.to(lx.src.len(), Kind::String);
        return;
    }

    let rest = lx.rest();
    lx.take(
        memchr3(b'\\', b'$', b'{', rest).unwrap_or(rest.len()),
        Kind::String,
    );

    if lx.pos < lx.src.len() {
        interpolation(lx);
    }
}
