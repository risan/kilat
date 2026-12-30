//! YAML.

use super::lexer::{Frame, Lexer, Mode, Prev, is_digit, is_space};
use super::{Kind, Lang};
use memchr::{memchr, memchr2};

pub fn code(lx: &mut Lexer) {
    if lx.pos == 0 {
        if lx.top.parens == 0 {
            lx.top.prev = Prev::Start;
        }

        if lx.starts_with(0, b"---") || lx.starts_with(0, b"...") {
            lx.take(3, Kind::Punctuation);
            lx.top.prev = Prev::Op;
        } else if lx.at(0) == b'%' {
            lx.to(lx.src.len(), Kind::Keyword);
        }
    }

    while lx.pos < lx.src.len() && lx.top.mode == Mode::Yaml {
        let byte = lx.at(lx.pos);
        let gap = is_space(lx.at(lx.pos + 1)) || lx.pos + 1 == lx.src.len();
        let flow = lx.top.parens > 0;
        let fresh = lx.top.prev != Prev::Value;

        match byte {
            _ if is_space(byte) => lx.spaces(),
            b'#' if lx.pos == 0 || is_space(lx.at(lx.pos - 1)) => lx.line_comment(),
            b'-' | b'?' if gap && lx.top.prev == Prev::Start => lx.take(1, Kind::Punctuation),
            b'"' | b'\'' if fresh => string_start(lx, byte),
            b'&' | b'*' if fresh && !gap => {
                lx.to(scalar_end(lx, true), Kind::Variable);
            }
            b'!' if fresh => lx.to(space_or_end(lx), Kind::Type),
            b'|' | b'>' if fresh && !flow => {
                let indent = block_indent(lx.src);
                let rest = lx.rest();
                let header = memchr(b'#', rest).unwrap_or(rest.len());
                lx.take(header, Kind::Operator);
                lx.line_comment();
                lx.top.prev = Prev::Start;
                lx.push(Frame::new(Mode::YamlBlock, Lang::Yaml).tag(indent as u32));
            }
            b'{' | b'[' if fresh => {
                lx.top.open_bracket(byte == b'{');
                lx.top.prev = Prev::Start;
                lx.take(1, Kind::Punctuation);
            }
            b'}' | b']' if flow => {
                lx.top.close_bracket();
                lx.top.prev = Prev::Value;
                lx.take(1, Kind::Punctuation);
            }
            b',' if flow => {
                lx.top.prev = Prev::Start;
                lx.take(1, Kind::Punctuation);
            }
            b':' if gap || flow => {
                lx.top.prev = Prev::Op;
                lx.take(1, Kind::Punctuation);
            }
            _ => scalar(lx),
        }
    }
}

fn space_or_end(lx: &Lexer) -> usize {
    let rest = lx.rest();
    lx.pos + rest.iter().position(|byte| is_space(*byte)).unwrap_or(rest.len())
}

/// The end of a scalar without quotes: a key ends at its colon, a value at a comment. The name of
/// an anchor also ends at a space.
fn scalar_end(lx: &Lexer, anchor: bool) -> usize {
    let flow = lx.top.parens > 0;
    let key = lx.top.prev == Prev::Start;
    let mut index = lx.pos + 1;

    while index < lx.src.len() {
        let byte = lx.at(index);
        let gap = is_space(lx.at(index + 1)) || index + 1 == lx.src.len();

        let ends = match byte {
            b':' => gap && (key || flow),
            b'#' => is_space(lx.at(index - 1)),
            b',' | b'}' | b']' | b'{' | b'[' => flow,
            _ => anchor && is_space(byte),
        };

        if ends {
            break;
        }

        index += 1;
    }

    index
}

fn scalar(lx: &mut Lexer) {
    let end = scalar_end(lx, false);
    let word = lx.src[lx.pos..end].trim_ascii_end();
    let key = lx.top.prev == Prev::Start && lx.at(end) == b':';

    let kind = match word {
        _ if key => Kind::Property,
        b"true" | b"false" | b"null" | b"~" | b"yes" | b"no" | b"on" | b"off" | b"True" | b"False" => {
            Kind::Constant
        }
        _ if is_number(word) => Kind::Number,
        _ => Kind::String,
    };
    let trimmed = lx.pos + word.len();
    lx.top.prev = Prev::Value;
    lx.to(trimmed.max(lx.pos + 1), kind);
}

fn is_number(word: &[u8]) -> bool {
    let digits = word.strip_prefix(b"-").unwrap_or(word);

    digits.first().is_some_and(|byte| is_digit(*byte))
        && digits
            .iter()
            .all(|byte| byte.is_ascii_hexdigit() || matches!(*byte, b'.' | b'_' | b'x' | b'o'))
        && digits.iter().filter(|byte| **byte == b'.').count() < 2
}

/// A quoted scalar, which is a key when a colon follows it.
fn string_start(lx: &mut Lexer, quote: u8) {
    let start = lx.pos + 1;
    let close = memchr2(quote, b'\\', &lx.src[start..]).map(|at| start + at);

    if let Some(close) = close
        && lx.at(close) == quote
        && lx.solid(close + 1) == b':'
        && lx.top.prev == Prev::Start
    {
        lx.top.prev = Prev::Value;
        lx.to(close + 1, Kind::Property);
        return;
    }

    lx.top.prev = Prev::Value;
    lx.take(1, Kind::String);
    lx.push(Frame::new(Mode::YamlString, Lang::Yaml).tag(quote.into()));
}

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
    } else if quote == b'\'' && lx.at(lx.pos + 1) == quote {
        lx.take(2, Kind::Escape);
    } else {
        lx.take(1, Kind::String);
        lx.pop();
    }
}

/// How far the node is indented whose text follows after `|`. The text is indented more.
fn block_indent(line: &[u8]) -> usize {
    let mut column = 0;
    let mut parent = 0;

    loop {
        match line.get(column) {
            Some(b' ') => column += 1,
            Some(b'-') if line.get(column + 1) == Some(&b' ') => {
                parent = column;
                column += 1;
            }
            // `- |` belongs to the dash, `- key: |` to the key.
            Some(b'|' | b'>') | None => return parent,
            Some(_) => return column,
        }
    }
}

pub fn block(lx: &mut Lexer) {
    let indent = lx.skip_spaces(lx.pos);

    if lx.pos == 0 && indent < lx.src.len() && indent <= lx.top.tag as usize {
        lx.pop();
        return;
    }

    lx.to(lx.src.len(), Kind::String);
}
