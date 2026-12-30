//! JSON, with the comments and the loose keys of JSONC and JSON5.

use super::lexer::{Lexer, Mode, is_digit, is_space, starts_ident};
use super::{Kind, Lang};
use memchr::memchr2;

pub fn code(lx: &mut Lexer) {
    while lx.pos < lx.src.len() && lx.top.mode == Mode::Json {
        let byte = lx.at(lx.pos);

        match byte {
            _ if is_space(byte) => lx.spaces(),
            b'"' | b'\'' => string(lx, byte),
            b'{' | b'}' | b'[' | b']' | b',' | b':' => lx.take(1, Kind::Punctuation),
            b'/' if lx.at(lx.pos + 1) == b'/' => lx.line_comment(),
            b'/' if lx.at(lx.pos + 1) == b'*' => lx.open_comment(Lang::Json),
            _ if is_digit(byte) || matches!(byte, b'-' | b'+' | b'.') => lx.number(),
            _ if starts_ident(byte) || byte == b'$' => {
                let end = lx.js_word_end(lx.pos);
                let kind = match &lx.src[lx.pos..end] {
                    _ if lx.solid(end) == b':' => Kind::Property,
                    b"true" | b"false" | b"null" | b"NaN" | b"Infinity" => Kind::Constant,
                    _ => Kind::Text,
                };
                lx.to(end, kind);
            }
            _ => lx.char(Kind::Text),
        }
    }
}

fn string(lx: &mut Lexer, quote: u8) {
    let start = lx.pos + 1;
    let end = memchr2(quote, b'\\', &lx.src[start..]).map(|at| start + at);

    // A key with an escape in it is rare enough to look like a value.
    match end {
        Some(end) if lx.at(end) == quote => {
            let key = lx.solid(end + 1) == b':';
            lx.to(end + 1, if key { Kind::Property } else { Kind::String });
        }
        _ => lx.quoted(),
    }
}
