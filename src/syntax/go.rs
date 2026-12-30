//! Go.

use super::lexer::{Frame, Lexer, Mode, Prev, is_capital, is_digit, is_space, starts_ident};
use super::{Kind, Lang};
use memchr::memchr;

/// The next name stands where a type belongs: `x Name`, `x *pkg.Name`, `x []Name`.
const TYPE_NEXT: u8 = 1;

pub fn code(lx: &mut Lexer) {
    while lx.pos < lx.src.len() && lx.top.mode == Mode::Go {
        let byte = lx.at(lx.pos);

        match byte {
            _ if is_space(byte) => lx.spaces(),
            _ if starts_ident(byte) => word(lx),
            _ if is_digit(byte) => {
                lx.top.prev = Prev::Value;
                lx.number();
            }
            b'"' => {
                lx.top.prev = Prev::Value;
                lx.quoted();
            }
            b'\'' => {
                lx.top.prev = Prev::Value;
                lx.quoted();
            }
            b'`' => {
                lx.top.prev = Prev::Value;
                lx.take(1, Kind::String);
                lx.push(Frame::new(Mode::GoRawString, Lang::Go));
            }
            b'/' if lx.at(lx.pos + 1) == b'/' => lx.line_comment(),
            b'/' if lx.at(lx.pos + 1) == b'*' => {
                lx.take(2, Kind::Comment);
                lx.push(Frame::new(Mode::Comment, Lang::Go));
            }
            _ => symbol(lx, byte),
        }
    }
}

fn symbol(lx: &mut Lexer, byte: u8) {
    // `x []T`, `x *T`, `x ...T` and `f() *T` announce a type; `a * b` and `x[i]` do not.
    let glued = !is_space(lx.at(lx.pos + 1));
    let after_space = lx.pos > 0 && is_space(lx.at(lx.pos - 1));
    let announces = match byte {
        b'*' => glued && after_space && lx.top.prev == Prev::Value,
        b'[' => lx.at(lx.pos + 1) == b']',
        _ => false,
    };

    if announces {
        lx.top.flags |= TYPE_NEXT;
    } else if !matches!(byte, b'*' | b'[' | b']' | b'.') {
        lx.top.flags &= !TYPE_NEXT;
    }

    match byte {
        b'{' | b'(' | b'[' => {
            lx.top.open_bracket(byte == b'{');
            lx.top.prev = if byte == b'{' { Prev::Start } else { Prev::Op };
            lx.take(1, Kind::Punctuation);
        }
        b'}' | b')' | b']' => {
            lx.top.close_bracket();
            lx.top.prev = Prev::Value;
            lx.take(1, Kind::Punctuation);
        }
        b'.' if lx.starts_with(lx.pos, b"...") => {
            lx.top.prev = Prev::Op;
            lx.top.flags |= TYPE_NEXT;
            lx.take(3, Kind::Operator);
        }
        b'.' => {
            lx.top.prev = Prev::Dot;
            lx.take(1, Kind::Punctuation);
        }
        b';' => {
            lx.top.prev = Prev::Start;
            lx.take(1, Kind::Punctuation);
        }
        b',' => {
            lx.top.prev = if lx.top.in_braces() { Prev::Start } else { Prev::Op };
            lx.take(1, Kind::Punctuation);
        }
        b':' if lx.at(lx.pos + 1) != b'=' => {
            lx.top.prev = Prev::Op;
            lx.take(1, Kind::Punctuation);
        }
        b':' | b'=' | b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^' | b'<' | b'>' | b'!' | b'~' => {
            lx.top.prev = Prev::Op;
            lx.take(1, Kind::Operator);
        }
        _ => lx.char(Kind::Text),
    }
}

fn word(lx: &mut Lexer) {
    let start = lx.pos;
    let end = lx.word_end(start);
    let word = &lx.src[start..end];
    let next_at = lx.skip_spaces(end);
    let next = lx.at(next_at);
    let first = lx.at_line_start();

    if lx.top.prev == Prev::Value && first {
        lx.top.prev = Prev::Start;
        lx.top.flags = 0;
    }

    let prev = lx.top.prev;
    let type_next = lx.top.flags & TYPE_NEXT != 0 || prev == Prev::Value;
    lx.top.prev = Prev::Value;

    if prev == Prev::Dot {
        lx.top.flags &= !TYPE_NEXT;
        let kind = match next {
            _ if type_next => Kind::Type,
            b'(' => Kind::Function,
            // `http.Server{` but not `if x.ok {`.
            b'{' if next_at == end && is_capital(word) => Kind::Type,
            _ => Kind::Property,
        };
        lx.to(end, kind);
        return;
    }

    if let Some(after) = keyword(word) {
        lx.top.prev = after;
        lx.top.flags &= !TYPE_NEXT;
        lx.to(end, Kind::Keyword);
        return;
    }

    if next == b'.' && type_next {
        // `r *http.Request`: the package first, then the type.
        lx.top.flags |= TYPE_NEXT;
        lx.to(end, Kind::Variable);
        return;
    }

    lx.top.flags &= !TYPE_NEXT;
    let spaced = next_at > end;

    let kind = match word {
        _ if prev == Prev::Func => Kind::Function,
        _ if prev == Prev::Type => Kind::Type,
        b"true" | b"false" | b"nil" | b"iota" => Kind::Constant,
        _ if is_builtin_type(word) && !(next == b':' && prev == Prev::Start) => Kind::Type,
        // A field with its type: `Name string`, `next *node`.
        _ if first
            && prev == Prev::Start
            && spaced
            && lx.top.in_braces()
            && (starts_ident(next) || matches!(next, b'*' | b'[') && !is_space(lx.at(next_at + 1))) =>
        {
            Kind::Property
        }
        // The name of a method follows its receiver.
        _ if next == b'(' => Kind::Function,
        _ if type_next => Kind::Type,
        _ if first && next == b'=' && is_capital(word) => Kind::Constant,
        _ if next == b':' && lx.at(next_at + 1) != b'=' && lx.top.in_braces() && prev == Prev::Start => {
            Kind::Property
        }
        _ if next == b'{' && !spaced || is_capital(word) => Kind::Type,
        _ => Kind::Variable,
    };
    lx.to(end, kind);
}

fn keyword(word: &[u8]) -> Option<Prev> {
    let after = match word {
        b"break" | b"continue" | b"default" | b"defer" | b"else" | b"fallthrough" | b"for" | b"go"
        | b"goto" | b"if" | b"select" | b"switch" | b"struct" | b"interface" => Prev::Start,
        b"case" | b"range" | b"return" | b"chan" | b"map" | b"import" => Prev::Op,
        b"const" | b"var" => Prev::Let,
        b"func" => Prev::Func,
        b"package" => Prev::Let,
        b"type" => Prev::Type,
        _ => return None,
    };

    Some(after)
}

fn is_builtin_type(word: &[u8]) -> bool {
    matches!(
        word,
        b"string"
            | b"int"
            | b"int8"
            | b"int16"
            | b"int32"
            | b"int64"
            | b"uint"
            | b"uint8"
            | b"uint16"
            | b"uint32"
            | b"uint64"
            | b"uintptr"
            | b"byte"
            | b"rune"
            | b"float32"
            | b"float64"
            | b"complex64"
            | b"complex128"
            | b"bool"
            | b"error"
            | b"any"
            | b"comparable"
    )
}

pub fn raw_string(lx: &mut Lexer) {
    let Some(at) = memchr(b'`', lx.rest()) else {
        lx.to(lx.src.len(), Kind::String);
        return;
    };

    lx.take(at + 1, Kind::String);
    lx.pop();
}
