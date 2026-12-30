//! Rust.

use super::lexer::{Frame, Lexer, Mode, Prev, is_capital, is_digit, is_screaming, is_space, starts_ident};
use super::{Kind, Lang};
use memchr::{memchr_iter, memchr2};

pub fn code(lx: &mut Lexer) {
    while lx.pos < lx.src.len() && lx.top.mode == Mode::Rust {
        let byte = lx.at(lx.pos);

        match byte {
            _ if is_space(byte) => lx.spaces(),
            _ if starts_ident(byte) => {
                if !prefixed_literal(lx) {
                    word(lx);
                }
            }
            _ if is_digit(byte) => {
                // In `pair.0.1` the numbers are names of fields.
                if lx.top.prev == Prev::Dot {
                    lx.to(lx.word_end(lx.pos), Kind::Property);
                } else {
                    lx.number();
                }

                lx.top.prev = Prev::Value;
            }
            b'"' => open_string(lx, 1),
            b'\'' => quote(lx),
            b'/' if lx.at(lx.pos + 1) == b'/' => line_comment(lx),
            b'/' if lx.at(lx.pos + 1) == b'*' => open_comment(lx),
            b'#' if lx.at(lx.pos + 1) == b'[' || lx.starts_with(lx.pos, b"#![") => {
                let len = if lx.at(lx.pos + 1) == b'[' { 2 } else { 3 };
                lx.take(len, Kind::Attribute);
                lx.push(Frame::new(Mode::RustAttribute, Lang::Rust));
            }
            _ => symbol(lx, byte),
        }
    }
}

fn symbol(lx: &mut Lexer, byte: u8) {
    let next = lx.at(lx.pos + 1);
    let glued = lx.pos > 0 && !is_space(lx.at(lx.pos - 1));

    match byte {
        // `Vec<T>` against `a < b`.
        b'<' if glued && !is_space(next) && next != b'=' => {
            lx.top.prev = Prev::Op;
            lx.take(1, Kind::Punctuation);
        }
        b'>' if glued && !matches!(lx.at(lx.pos - 1), b'-' | b'=') && next != b'=' => {
            lx.top.prev = Prev::Op;
            lx.take(1, Kind::Punctuation);
        }
        b'$' if starts_ident(next) => {
            lx.top.prev = Prev::Value;
            lx.to(lx.word_end(lx.pos + 1), Kind::Variable);
        }
        b'{' | b'(' | b'[' => {
            lx.top.open_bracket(byte == b'{');
            lx.top.prev = Prev::Start;
            lx.take(1, Kind::Punctuation);
        }
        b'}' | b')' | b']' => {
            lx.top.close_bracket();
            lx.top.prev = Prev::Value;
            lx.take(1, Kind::Punctuation);
        }
        b':' if next == b':' => {
            lx.top.prev = Prev::Path;
            lx.take(2, Kind::Punctuation);
        }
        b'.' if next == b'.' => {
            lx.top.prev = Prev::Op;
            lx.take(if lx.at(lx.pos + 2) == b'=' { 3 } else { 2 }, Kind::Operator);
        }
        b'.' => {
            lx.top.prev = Prev::Dot;
            lx.take(1, Kind::Punctuation);
        }
        b',' | b';' => {
            lx.top.prev = Prev::Start;
            lx.take(1, Kind::Punctuation);
        }
        b':' => {
            lx.top.prev = Prev::Op;
            lx.take(1, Kind::Punctuation);
        }
        b'=' | b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^' | b'!' | b'<' | b'>' | b'?' | b'@'
        | b'$' | b'#' | b'~' => {
            lx.top.prev = Prev::Op;
            lx.take(1, Kind::Operator);
        }
        _ => lx.char(Kind::Text),
    }
}

/// `r"..."`, `r#"..."#`, `b"..."`, `c"..."`, `br"..."`, `b'x'` and names such as `r#type`.
fn prefixed_literal(lx: &mut Lexer) -> bool {
    let prefix = match lx.rest() {
        [b'b' | b'c', b'r', b'"' | b'#', ..] => 2,
        [b'r', b'"' | b'#', ..] => 1,
        [b'b' | b'c', b'"', ..] => {
            open_string(lx, 2);
            return true;
        }
        [b'b', b'\'', ..] => {
            lx.take(1, Kind::String);
            lx.quoted();
            lx.top.prev = Prev::Value;
            return true;
        }
        _ => return false,
    };

    let hashes = lx.src[lx.pos + prefix..]
        .iter()
        .take_while(|byte| **byte == b'#')
        .count();

    if lx.at(lx.pos + prefix + hashes) == b'"' {
        lx.top.prev = Prev::Value;
        lx.take(prefix + hashes + 1, Kind::String);
        lx.push(Frame::new(Mode::RustRawString, Lang::Rust).tag(hashes as u32));
        return true;
    }

    // A raw identifier, which is never a keyword.
    if prefix == 1 && hashes == 1 && starts_ident(lx.at(lx.pos + 2)) {
        let end = lx.word_end(lx.pos + 2);
        let kind = match lx.top.prev {
            Prev::Func => Kind::Function,
            Prev::Dot => Kind::Property,
            _ if lx.at(end) == b'(' => Kind::Function,
            _ => Kind::Variable,
        };
        lx.to(end, kind);
        lx.top.prev = Prev::Value;
        return true;
    }

    false
}

fn open_string(lx: &mut Lexer, len: usize) {
    lx.top.prev = Prev::Value;
    lx.take(len, Kind::String);
    lx.push(Frame::new(Mode::RustString, Lang::Rust));
}

/// A character or a lifetime.
fn quote(lx: &mut Lexer) {
    let start = lx.pos + 1;
    let is_name = starts_ident(lx.at(start));
    let end = lx.word_end(start);
    let single = lx.at(lx.char_end(start)) == b'\'';

    if is_name && !single {
        lx.to(end, Kind::Attribute);
        return;
    }

    lx.top.prev = Prev::Value;

    if single || lx.at(start) == b'\\' {
        lx.quoted();
    } else {
        lx.take(1, Kind::Operator);
    }
}

fn line_comment(lx: &mut Lexer) {
    let third = lx.at(lx.pos + 2);
    let doc = third == b'!' || third == b'/' && lx.at(lx.pos + 3) != b'/';
    lx.to(lx.src.len(), if doc { Kind::DocComment } else { Kind::Comment });
}

fn open_comment(lx: &mut Lexer) {
    let third = lx.at(lx.pos + 2);
    let doc = third == b'!' || third == b'*' && !matches!(lx.at(lx.pos + 3), b'*' | b'/');
    lx.take(2, if doc { Kind::DocComment } else { Kind::Comment });
    lx.push(Frame::new(Mode::NestedComment, Lang::Rust).flags(doc.into()));
}

/// Block comments nest: `parens` counts the inner ones.
pub fn comment(lx: &mut Lexer) {
    let kind = if lx.top.flags == 1 {
        Kind::DocComment
    } else {
        Kind::Comment
    };
    let start = lx.pos;
    // The end of the last delimiter, because `/*/` opens but does not close.
    let mut used = 0;

    for at in memchr_iter(b'/', lx.rest()) {
        if at > used && lx.at(start + at - 1) == b'*' {
            if lx.top.parens == 0 {
                lx.to(start + at + 1, kind);
                lx.pop();
                return;
            }

            lx.top.close();
            used = at + 1;
        } else if at >= used && lx.at(start + at + 1) == b'*' {
            lx.top.open();
            used = at + 2;
        }
    }

    lx.to(lx.src.len(), kind);
}

pub fn string(lx: &mut Lexer) {
    let Some(at) = memchr2(b'"', b'\\', lx.rest()) else {
        lx.to(lx.src.len(), Kind::String);
        return;
    };

    lx.take(at, Kind::String);

    if lx.at(lx.pos) == b'"' {
        lx.take(1, Kind::String);
        lx.pop();
    } else {
        lx.escape();
    }
}

/// `tag` is the count of hashes around the string.
pub fn raw_string(lx: &mut Lexer) {
    let hashes = lx.top.tag as usize;
    let rest = lx.rest();
    let close = memchr_iter(b'"', rest).find(|&at| {
        rest[at + 1..]
            .iter()
            .take_while(|byte| **byte == b'#')
            .take(hashes)
            .count()
            == hashes
    });

    match close {
        Some(at) => {
            lx.take(at + 1 + hashes, Kind::String);
            lx.pop();
        }
        None => lx.to(lx.src.len(), Kind::String),
    }
}

/// Inside `#[...]`, after the opening bracket.
pub fn attribute(lx: &mut Lexer) {
    let rest = lx.rest();
    let special = |byte: &u8| matches!(*byte, b'[' | b']' | b'"');
    lx.take(
        rest.iter().position(special).unwrap_or(rest.len()),
        Kind::Attribute,
    );

    match lx.at(lx.pos) {
        b'"' => {
            lx.take(1, Kind::String);
            lx.push(Frame::new(Mode::RustString, Lang::Rust));
        }
        b'[' => {
            lx.top.open();
            lx.take(1, Kind::Attribute);
        }
        b']' => {
            lx.take(1, Kind::Attribute);

            if lx.top.parens == 0 {
                lx.pop();
            } else {
                lx.top.close();
            }
        }
        _ => {}
    }
}

fn word(lx: &mut Lexer) {
    let start = lx.pos;
    let end = lx.word_end(start);
    let word = &lx.src[start..end];
    let next = lx.at(end);
    let prev = lx.top.prev;
    let path_next = next == b':' && lx.at(end + 1) == b':';
    lx.top.prev = Prev::Value;

    let kind = match prev {
        Prev::Dot => match next {
            _ if word == b"await" => Kind::Keyword,
            b'(' => Kind::Function,
            b':' if lx.starts_with(end, b"::<") => Kind::Function,
            _ => Kind::Property,
        },
        Prev::Func => Kind::Function,
        Prev::Type if !path_next => Kind::Type,
        _ if next == b'!' && lx.at(end + 1) != b'=' => Kind::Function,
        _ => {
            if let Some(after) = keyword(word) {
                lx.top.prev = after;
                Kind::Keyword
            } else {
                name_kind(lx, word, prev, end)
            }
        }
    };

    // `macro_rules! name`
    if word == b"macro_rules" && next == b'!' {
        lx.to(end, kind);
        lx.take(1, Kind::Operator);
        lx.spaces();
        lx.to(lx.word_end(lx.pos), Kind::Function);
        return;
    }

    lx.to(end, kind);
}

fn name_kind(lx: &Lexer, word: &[u8], prev: Prev, end: usize) -> Kind {
    let next = lx.at(end);
    let solid_at = lx.skip_spaces(end);
    let solid = lx.at(solid_at);
    let path_next = next == b':' && lx.at(end + 1) == b':';

    match word {
        b"self" => Kind::SpecialVariable,
        b"Self" => Kind::Type,
        b"true" | b"false" => Kind::Constant,
        _ if is_builtin_type(word) && next != b'(' => Kind::Type,
        _ if is_screaming(word) => Kind::Constant,
        _ if is_capital(word) => Kind::Type,
        _ if next == b'(' || lx.starts_with(end, b"::<") => Kind::Function,
        _ if path_next => Kind::Variable,
        // The name of a field, in a struct or a literal.
        _ if solid == b':'
            && lx.at(solid_at + 1) != b':'
            && lx.top.in_braces()
            && matches!(prev, Prev::Start | Prev::Value) =>
        {
            Kind::Property
        }
        _ => Kind::Variable,
    }
}

fn keyword(word: &[u8]) -> Option<Prev> {
    let after = match word {
        b"as" | b"async" | b"await" | b"box" | b"break" | b"const" | b"continue" | b"crate" | b"dyn"
        | b"else" | b"extern" | b"for" | b"if" | b"impl" | b"in" | b"loop" | b"match" | b"mod" | b"move"
        | b"return" | b"static" | b"super" | b"try" | b"unsafe" | b"use" | b"where" | b"while" | b"yield" => {
            Prev::Op
        }
        b"let" | b"mut" | b"ref" => Prev::Let,
        b"pub" => Prev::Start,
        b"fn" => Prev::Func,
        b"enum" | b"struct" | b"trait" | b"type" => Prev::Type,
        _ => return None,
    };

    Some(after)
}

fn is_builtin_type(word: &[u8]) -> bool {
    matches!(
        word,
        b"u8"
            | b"u16"
            | b"u32"
            | b"u64"
            | b"u128"
            | b"usize"
            | b"i8"
            | b"i16"
            | b"i32"
            | b"i64"
            | b"i128"
            | b"isize"
            | b"f32"
            | b"f64"
            | b"bool"
            | b"char"
            | b"str"
    )
}
