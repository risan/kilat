//! CSS, SCSS and LESS.

use super::lexer::{Frame, Lexer, Mode, is_digit, is_ident, is_space, starts_ident};
use super::{Kind, Lang};
use memchr::{memchr, memchr3_iter};

// What the current statement is, in the low bits of the flags.
const START: u8 = 0;
const SELECTOR: u8 = 1;
const VALUE: u8 = 2;
/// After the name of an at-rule.
const PRELUDE: u8 = 3;
const STATE: u8 = 3;

/// Between braces.
const BLOCK: u8 = 4;
/// Between `#{` and `}`.
const HOLE: u8 = 8;

fn set_state(lx: &mut Lexer, state: u8) {
    lx.top.flags = lx.top.flags & !STATE | state;
}

pub fn code(lx: &mut Lexer) {
    // A semicolon that is not there yet must not break the next line.
    if lx.pos == 0 && lx.top.flags == BLOCK | VALUE && lx.top.parens == 0 {
        let start = lx.skip_spaces(0);

        if is_declaration(lx, start) {
            set_state(lx, START);
        }
    }

    while lx.pos < lx.src.len() && lx.top.mode == Mode::Css {
        let byte = lx.at(lx.pos);
        let next = lx.at(lx.pos + 1);

        match byte {
            _ if is_space(byte) => lx.spaces(),
            b'/' if next == b'*' => {
                lx.take(2, Kind::Comment);
                lx.push(Frame::new(Mode::Comment, lx.top.lang));
            }
            b'/' if next == b'/' && lx.top.lang == Lang::Scss => lx.line_comment(),
            b'{' => {
                lx.take(1, Kind::Punctuation);
                lx.top.parens = 0;
                set_state(lx, START);
                lx.push(Frame::new(Mode::Css, lx.top.lang).flags(BLOCK));
            }
            b'}' => close_brace(lx),
            b';' => {
                lx.take(1, Kind::Punctuation);
                lx.top.parens = 0;
                set_state(lx, START);
            }
            b'"' | b'\'' => lx.quoted(),
            b'\\' => {
                // An escaped quote or brace has no meaning here.
                lx.take(1, Kind::Escape);

                if lx.pos < lx.src.len() {
                    lx.char(Kind::Escape);
                }
            }
            b'#' if next == b'{' => {
                lx.take(2, Kind::Punctuation);
                lx.push(Frame::new(Mode::Css, lx.top.lang).flags(HOLE | VALUE));
            }
            _ => match lx.top.flags & STATE {
                START => statement(lx, byte),
                SELECTOR => selector(lx, byte),
                _ => value(lx, byte),
            },
        }
    }
}

fn close_brace(lx: &mut Lexer) {
    let flags = lx.top.flags;
    lx.take(1, Kind::Punctuation);

    if flags & (BLOCK | HOLE) != 0 {
        lx.pop();
    }

    if flags & HOLE == 0 {
        lx.top.parens = 0;
        set_state(lx, START);
    }
}

fn statement(lx: &mut Lexer, byte: u8) {
    let end = lx.dashed_end(lx.pos + 1);

    match byte {
        b'@' => {
            let variable = lx.solid(end) == b':';
            lx.to(end, if variable { Kind::Variable } else { Kind::Keyword });
            set_state(lx, if variable { VALUE } else { PRELUDE });
        }
        b'$' => {
            lx.to(end, Kind::Variable);
            set_state(lx, VALUE);
        }
        b'-' if lx.at(lx.pos + 1) == b'-' && lx.solid(end) == b':' => {
            lx.to(end, Kind::Variable);
            set_state(lx, VALUE);
        }
        _ if lx.top.flags & BLOCK != 0 && is_declaration(lx, lx.pos) => {
            lx.to(end, Kind::Property);
            set_state(lx, VALUE);
        }
        _ => set_state(lx, SELECTOR),
    }
}

/// `color: red` against the nested selector `a:hover {`.
fn is_declaration(lx: &Lexer, start: usize) -> bool {
    let first = lx.at(start);

    if !starts_ident(first) && first != b'-' {
        return false;
    }

    let colon = lx.skip_spaces(lx.dashed_end(start));

    if lx.at(colon) != b':' || lx.at(colon + 1) == b':' {
        return false;
    }

    let rest = &lx.src[colon..];
    let end = memchr3_iter(b'{', b'}', b';', rest).find(|&at| rest[at] != b'{' || rest[at - 1] != b'#');

    match end.map(|at| rest[at]) {
        // `font: { family: x }` nests properties in SCSS.
        Some(b'{') => lx.solid(colon + 1) == b'{',
        Some(_) => true,
        None => !rest.trim_ascii_end().ends_with(b",") || is_space(lx.at(colon + 1)),
    }
}

fn selector(lx: &mut Lexer, byte: u8) {
    let next = lx.at(lx.pos + 1);
    // Asked only where a name is read: a long `1-1-1` would else be scanned from each of its bytes.
    let end = || escaped_end(lx, lx.pos + 1);

    match byte {
        b'.' if is_digit(next) => number(lx),
        b'.' | b'#' | b'%' if end() > lx.pos + 1 => lx.to(end(), Kind::Attribute),
        b':' => {
            let start = lx.pos + if next == b':' { 2 } else { 1 };
            lx.to(lx.dashed_end(start), Kind::Keyword);
        }
        b'&' => {
            let end = end();
            lx.take(1, Kind::SpecialVariable);
            lx.to(end, Kind::Attribute);
        }
        b'[' => {
            lx.take(1, Kind::Punctuation);
            lx.spaces();
            lx.to(lx.dashed_end(lx.pos), Kind::Attribute);
        }
        b'*' if next != b'=' => lx.take(1, Kind::Tag),
        b'>' | b'+' | b'~' | b'=' | b'^' | b'$' | b'|' | b'*' => lx.take(1, Kind::Operator),
        b',' | b'(' | b')' | b']' => lx.take(1, Kind::Punctuation),
        _ if is_digit(byte) => number(lx),
        _ if is_ident(byte) => {
            // The value in `[type=text]`.
            let value = lx.pos > 0 && lx.at(lx.pos - 1) == b'=';
            lx.to(end(), if value { Kind::String } else { Kind::Tag });
        }
        _ => lx.char(Kind::Text),
    }
}

/// The end of a name that may hold escapes, such as `.md\:w-1\/2`.
fn escaped_end(lx: &Lexer, index: usize) -> usize {
    let mut end = lx.dashed_end(index);

    while lx.at(end) == b'\\' && end + 1 < lx.src.len() {
        end = lx.dashed_end(lx.char_end(end + 1));
    }

    end
}

fn number(lx: &mut Lexer) {
    let mut end = lx.pos + 1;

    while is_digit(lx.at(end)) || lx.at(end) == b'.' && is_digit(lx.at(end + 1)) {
        end += 1;
    }

    if matches!(lx.at(end), b'e' | b'E') && is_digit(lx.at(end + 1)) {
        end = lx.word_end(end);
    }

    lx.to(end, Kind::Number);

    if lx.at(end) == b'%' {
        lx.take(1, Kind::Keyword);
    } else {
        lx.to(lx.word_end(end), Kind::Keyword);
    }
}

fn value(lx: &mut Lexer, byte: u8) {
    let next = lx.at(lx.pos + 1);
    let end = || lx.dashed_end(lx.pos + 1);
    let prelude = lx.top.flags & STATE == PRELUDE;

    match byte {
        _ if is_digit(byte) => number(lx),
        b'.' | b'-' | b'+' if is_digit(next) => number(lx),
        b'-' if next == b'.' && is_digit(lx.at(lx.pos + 2)) => {
            lx.take(1, Kind::Number);
            number(lx);
        }
        b'#' if end() > lx.pos + 1 => {
            let end = end();
            let hex = lx.src[lx.pos + 1..end].iter().all(u8::is_ascii_hexdigit);
            lx.to(end, if hex { Kind::Number } else { Kind::Attribute });
        }
        b'.' | b'%' if prelude && starts_ident(next) => lx.to(end(), Kind::Attribute),
        b'$' | b'@' if end() > lx.pos + 1 => lx.to(end(), Kind::Variable),
        b'-' if next == b'-' => lx.to(end(), Kind::Variable),
        b'!' if starts_ident(next) => lx.to(end(), Kind::Keyword),
        b'(' => {
            lx.top.open();
            lx.take(1, Kind::Punctuation);
        }
        b')' => {
            lx.top.close();
            lx.take(1, Kind::Punctuation);
        }
        b',' | b':' | b'.' | b'[' | b']' => lx.take(1, Kind::Punctuation),
        b'+' | b'*' | b'/' | b'=' | b'<' | b'>' | b'%' | b'&' | b'|' | b'~' | b'!' => {
            lx.take(1, Kind::Operator);
        }
        _ if is_ident(byte) || byte == b'-' && is_ident(next) => name(lx, end(), prelude),
        b'-' => lx.take(1, Kind::Operator),
        _ => lx.char(Kind::Text),
    }
}

fn name(lx: &mut Lexer, end: usize, prelude: bool) {
    let word = &lx.src[lx.pos..end];

    if lx.at(end) == b'(' {
        lx.to(end, Kind::Function);

        // An address without quotes may hold anything, `//` and `;` included.
        if word.eq_ignore_ascii_case(b"url") && !matches!(lx.solid(end + 1), b'"' | b'\'' | b'$' | b'#') {
            lx.take(1, Kind::Punctuation);
            let close = memchr(b')', lx.rest()).unwrap_or(lx.rest().len());
            lx.take(close, Kind::String);
            lx.take(1, Kind::Punctuation);
        }

        return;
    }

    let keyword = prelude
        && matches!(
            word,
            b"and"
                | b"or"
                | b"not"
                | b"only"
                | b"in"
                | b"from"
                | b"to"
                | b"through"
                | b"if"
                | b"as"
                | b"with"
        );

    let kind = match word {
        _ if keyword => Kind::Keyword,
        _ if lx.top.parens > 0 && lx.solid(end) == b':' => Kind::Property,
        _ => Kind::Constant,
    };
    lx.to(end, kind);
}
