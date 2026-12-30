//! TOML, INI and `.env` files.

use super::lexer::{Frame, Lexer, Mode, Prev, is_digit, is_ident, is_space, starts_ident};
use super::{Kind, Lang};
use memchr::{memchr, memchr2};

pub fn code(lx: &mut Lexer) {
    if lx.pos == 0 && lx.top.parens == 0 {
        lx.top.prev = Prev::Start;
    }

    while lx.pos < lx.src.len() && lx.top.mode == Mode::Toml {
        let byte = lx.at(lx.pos);
        let start = lx.at_line_start();
        let gap = start || is_space(lx.at(lx.pos - 1));

        match byte {
            _ if is_space(byte) => lx.spaces(),
            b'#' if gap => lx.line_comment(),
            b';' if start => lx.line_comment(),
            b'[' if start && lx.top.parens == 0 => section(lx),
            _ if lx.top.prev == Prev::Start && !matches!(byte, b'}' | b']' | b',' | b'{' | b'[') => key(lx),
            _ => value(lx, byte),
        }
    }
}

/// `[name]` and `[[name]]`
fn section(lx: &mut Lexer) {
    let open = if lx.at(lx.pos + 1) == b'[' { 2 } else { 1 };
    lx.take(open, Kind::Punctuation);
    let rest = lx.rest();
    lx.take(memchr(b']', rest).unwrap_or(rest.len()), Kind::Type);

    while lx.at(lx.pos) == b']' {
        lx.take(1, Kind::Punctuation);
    }

    lx.top.prev = Prev::Value;
}

fn key(lx: &mut Lexer) {
    if lx.starts_with(lx.pos, b"export ") {
        lx.take(6, Kind::Keyword);
        return;
    }

    let rest = lx.rest();
    let quote = matches!(rest[0], b'"' | b'\'')
        .then(|| memchr(rest[0], &rest[1..]))
        .flatten();
    let name = quote.map_or(0, |at| at + 2);
    let end = memchr2(b'=', b':', &rest[name..]).map(|at| name + at);

    let Some(end) = end else {
        lx.top.prev = Prev::Value;
        lx.to(lx.src.len(), Kind::Text);
        return;
    };

    let len = rest[..end].trim_ascii_end().len();
    lx.take(len, Kind::Property);
    lx.spaces();
    lx.take(1, Kind::Operator);
    lx.top.prev = Prev::Op;
}

fn value(lx: &mut Lexer, byte: u8) {
    match byte {
        b'"' | b'\'' => {
            let triple = lx.at(lx.pos + 1) == byte && lx.at(lx.pos + 2) == byte;

            if triple {
                lx.take(3, Kind::String);
                lx.push(Frame::new(Mode::TomlString, Lang::Toml).tag(byte.into()));
            } else if byte == b'"' {
                lx.quoted();
            } else {
                let end = memchr(byte, &lx.rest()[1..]).map_or(lx.src.len(), |at| lx.pos + at + 2);
                lx.to(end, Kind::String);
            }
        }
        b'[' | b'{' => {
            lx.top.open_bracket(byte == b'{');
            lx.top.prev = if byte == b'{' { Prev::Start } else { Prev::Op };
            lx.take(1, Kind::Punctuation);
        }
        b']' | b'}' => {
            lx.top.close_bracket();
            lx.top.prev = Prev::Op;
            lx.take(1, Kind::Punctuation);
        }
        b',' => {
            let key_next = lx.top.parens > 0 && lx.top.in_braces();
            lx.top.prev = if key_next { Prev::Start } else { Prev::Op };
            lx.take(1, Kind::Punctuation);
        }
        b'$' if lx.at(lx.pos + 1) == b'{' || starts_ident(lx.at(lx.pos + 1)) => {
            let rest = lx.rest();
            let end = if rest[1] == b'{' {
                memchr(b'}', rest).map_or(rest.len(), |at| at + 1)
            } else {
                lx.word_end(lx.pos + 1) - lx.pos
            };
            lx.take(end, Kind::Variable);
        }
        _ => plain(lx),
    }
}

fn plain(lx: &mut Lexer) {
    let rest = lx.rest();
    let ends = |byte: &u8| is_space(*byte) || matches!(*byte, b',' | b']' | b'}' | b'"' | b'$');
    let len = rest.iter().position(ends).unwrap_or(rest.len()).max(1);
    let word = &rest[..len.min(rest.len())];
    let digits = word
        .strip_prefix(b"-")
        .or(word.strip_prefix(b"+"))
        .unwrap_or(word);
    let number = |byte: &u8| is_ident(*byte) || matches!(*byte, b'.' | b':' | b'-' | b'+');

    let kind = match word {
        b"true" | b"false" | b"null" | b"on" | b"off" | b"yes" | b"no" | b"True" | b"False" => Kind::Constant,
        _ if is_digit(digits.first().copied().unwrap_or(0)) && digits.iter().all(number) => Kind::Number,
        _ => Kind::String,
    };

    if len == 1 && !word[0].is_ascii() {
        lx.char(kind);
    } else {
        lx.take(len, kind);
    }
}

/// Inside three quotes; `tag` is the quote.
pub fn string(lx: &mut Lexer) {
    let quote = lx.top.tag as u8;
    let escape = if quote == b'"' { b'\\' } else { quote };

    let Some(at) = memchr2(quote, escape, lx.rest()) else {
        lx.to(lx.src.len(), Kind::String);
        return;
    };

    lx.take(at, Kind::String);

    if lx.at(lx.pos) == b'\\' {
        lx.escape();
    } else if lx.at(lx.pos + 1) == quote && lx.at(lx.pos + 2) == quote {
        lx.take(3, Kind::String);
        lx.pop();
    } else {
        lx.take(1, Kind::String);
    }
}
