//! Python.

use super::lexer::{Frame, Lexer, Mode, Prev, is_capital, is_digit, is_screaming, is_space, starts_ident};
use super::{Kind, Lang};

/// `{}` in an f-string: the matching brace or a colon ends the frame.
const HOLE: u8 = 1;

// Flags of a `PythonString` frame. `tag` is the quote.
const TRIPLE: u8 = 1;
const FORMATTED: u8 = 2;
const RAW: u8 = 4;
const DOC: u8 = 8;
/// The line ended in a backslash, so a string in single quotes goes on.
const CONTINUED: u8 = 16;

pub fn code(lx: &mut Lexer) {
    // Outside of brackets every line is a new statement.
    if lx.pos == 0 && lx.top.parens == 0 && lx.top.flags & HOLE == 0 {
        lx.top.prev = Prev::Start;
    }

    while lx.pos < lx.src.len() && lx.top.mode == Mode::Python {
        let byte = lx.at(lx.pos);

        match byte {
            _ if is_space(byte) => lx.spaces(),
            _ if starts_ident(byte) => {
                if !prefixed_string(lx) {
                    word(lx);
                }
            }
            _ if is_digit(byte) => {
                lx.top.prev = Prev::Value;
                lx.number();
            }
            b'"' | b'\'' => open_string(lx, 0, 0),
            b'#' => lx.line_comment(),
            b'@' if lx.top.prev == Prev::Start && starts_ident(lx.at(lx.pos + 1)) => decorator(lx),
            _ => symbol(lx, byte),
        }
    }
}

fn symbol(lx: &mut Lexer, byte: u8) {
    if lx.top.flags & HOLE != 0 && lx.top.parens == 0 {
        match byte {
            b'}' => {
                lx.take(1, Kind::Punctuation);
                lx.pop();
                return;
            }
            b':' if lx.at(lx.pos + 1) != b'=' => {
                lx.take(1, Kind::Punctuation);
                lx.top = Frame::new(Mode::PythonFormat, Lang::Python);
                return;
            }
            _ => {}
        }
    }

    match byte {
        b'(' | b'[' | b'{' => {
            lx.top.open();
            lx.top.prev = Prev::Op;
            lx.take(1, Kind::Punctuation);
        }
        b')' | b']' | b'}' => {
            lx.top.close();
            lx.top.prev = Prev::Value;
            lx.take(1, Kind::Punctuation);
        }
        b'.' if is_digit(lx.at(lx.pos + 1)) => {
            lx.top.prev = Prev::Value;
            lx.number();
        }
        b'.' => {
            lx.top.prev = Prev::Dot;
            lx.take(1, Kind::Punctuation);
        }
        b',' | b':' | b';' => {
            // `if x: match = 1`: a statement may follow the colon.
            lx.top.prev = if lx.top.parens == 0 && byte != b',' {
                Prev::Start
            } else {
                Prev::Op
            };
            lx.take(1, Kind::Punctuation);
        }
        b'=' | b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^' | b'~' | b'<' | b'>' | b'!' | b'@' => {
            lx.top.prev = Prev::Op;
            lx.take(1, Kind::Operator);
        }
        _ => lx.char(Kind::Text),
    }
}

fn decorator(lx: &mut Lexer) {
    let mut end = lx.word_end(lx.pos + 1);

    while lx.at(end) == b'.' && starts_ident(lx.at(end + 1)) {
        end = lx.word_end(end + 1);
    }

    lx.top.prev = Prev::Value;
    lx.to(end, Kind::Attribute);
}

/// `f"..."`, `rb'...'` and the like.
fn prefixed_string(lx: &mut Lexer) -> bool {
    let letters = lx
        .rest()
        .iter()
        .take(3)
        .take_while(|byte| matches!(byte.to_ascii_lowercase(), b'r' | b'b' | b'f' | b'u' | b't'));
    let len = letters.count();

    if len == 0 || len > 2 || !matches!(lx.at(lx.pos + len), b'"' | b'\'') {
        return false;
    }

    let mut flags = 0;

    for byte in &lx.rest()[..len] {
        match byte.to_ascii_lowercase() {
            b'f' | b't' => flags |= FORMATTED,
            b'r' => flags |= RAW,
            _ => {}
        }
    }

    open_string(lx, len, flags);
    true
}

fn open_string(lx: &mut Lexer, prefix: usize, mut flags: u8) {
    let quote_at = lx.pos + prefix;
    let quote = lx.at(quote_at);
    let triple = lx.at(quote_at + 1) == quote && lx.at(quote_at + 2) == quote;

    if triple {
        flags |= TRIPLE;

        // A string that is a whole statement documents what it stands in.
        if lx.top.prev == Prev::Start && lx.at_line_start() && lx.top.parens == 0 {
            flags |= DOC;
        }
    }

    lx.top.prev = Prev::Value;
    let kind = if flags & DOC != 0 {
        Kind::DocComment
    } else {
        Kind::String
    };
    lx.take(prefix + if triple { 3 } else { 1 }, kind);
    lx.push(
        Frame::new(Mode::PythonString, Lang::Python)
            .tag(quote.into())
            .flags(flags),
    );
}

pub fn string(lx: &mut Lexer) {
    let quote = lx.top.tag as u8;
    let flags = lx.top.flags;
    let kind = if flags & DOC != 0 {
        Kind::DocComment
    } else {
        Kind::String
    };
    lx.top.flags &= !CONTINUED;

    let rest = lx.rest();
    let formatted = flags & FORMATTED != 0;
    let special = |byte: &u8| *byte == quote || *byte == b'\\' || formatted && matches!(*byte, b'{' | b'}');
    lx.take(rest.iter().position(special).unwrap_or(rest.len()), kind);
    let byte = lx.at(lx.pos);
    let next = lx.at(lx.pos + 1);

    if lx.pos == lx.src.len() {
        return;
    }

    match byte {
        b'\\' if lx.pos + 1 == lx.src.len() => {
            lx.top.flags |= CONTINUED;
            lx.take(1, Kind::Escape);
        }
        b'\\' if flags & RAW != 0 => lx.take(2, kind),
        b'\\' => lx.escape(),
        b'{' | b'}' if next == byte => lx.take(2, Kind::Escape),
        b'{' => {
            lx.take(1, Kind::Punctuation);
            lx.push(Frame::base(Lang::Python).flags(HOLE).prev(Prev::Op));
        }
        b'}' => lx.take(1, kind),
        _ if flags & TRIPLE == 0 => {
            lx.take(1, kind);
            lx.pop();
        }
        _ if next == quote && lx.at(lx.pos + 2) == quote => {
            lx.take(3, kind);
            lx.pop();
        }
        _ => lx.take(1, kind),
    }
}

/// The part after the colon in `{value:>10}`, which may hold braces again.
pub fn format(lx: &mut Lexer) {
    let rest = lx.rest();
    let special = |byte: &u8| matches!(*byte, b'{' | b'}' | b'"' | b'\'');
    lx.take(rest.iter().position(special).unwrap_or(rest.len()), Kind::Escape);

    match lx.at(lx.pos) {
        b'{' => {
            lx.take(1, Kind::Punctuation);
            lx.push(Frame::base(Lang::Python).flags(HOLE).prev(Prev::Op));
        }
        b'}' => {
            lx.take(1, Kind::Punctuation);
            lx.pop();
        }
        // A broken hole: let the string see its quote.
        b'"' | b'\'' => lx.pop(),
        _ => {}
    }
}

/// A string in single quotes ends with its line, together with all holes in it.
pub fn end_line(lx: &mut Lexer) {
    let in_string = |frame: &Frame| frame.mode != Mode::Python || frame.flags & HOLE != 0;
    let ends = |frame: Frame| frame.mode == Mode::PythonString && frame.flags & (TRIPLE | CONTINUED) == 0;
    let open = lx
        .frames()
        .take_while(in_string)
        .enumerate()
        .filter(|(_, frame)| ends(*frame))
        .last()
        .map_or(0, |(index, _)| index + 1);

    for _ in 0..open {
        lx.pop();
    }
}

fn word(lx: &mut Lexer) {
    let start = lx.pos;
    let end = lx.word_end(start);
    let word = &lx.src[start..end];
    let next_at = lx.skip_spaces(end);
    let next = lx.at(next_at);
    let prev = lx.top.prev;
    lx.top.prev = Prev::Value;

    if prev == Prev::Dot && word != b"import" {
        let kind = match next {
            b'(' if is_capital(word) && !is_screaming(word) => Kind::Type,
            b'(' => Kind::Function,
            _ if is_screaming(word) => Kind::Constant,
            _ if is_capital(word) => Kind::Type,
            _ => Kind::Property,
        };
        lx.to(end, kind);
        return;
    }

    let soft = prev == Prev::Start && is_soft_keyword(lx, word, end, next_at);

    if let Some(after) = keyword(word)
        && (soft || !matches!(word, b"match" | b"case" | b"type"))
    {
        lx.top.prev = after;
        lx.to(end, Kind::Keyword);
        return;
    }

    let assigned = next == b'=' && lx.at(next_at + 1) != b'=';

    let kind = match word {
        _ if prev == Prev::Func => Kind::Function,
        _ if prev == Prev::Type => Kind::Type,
        b"True" | b"False" | b"None" | b"NotImplemented" | b"Ellipsis" => Kind::Constant,
        b"self" | b"cls" => Kind::SpecialVariable,
        // A keyword argument: `open(path, mode="r")`.
        _ if assigned && lx.top.parens > 0 && next_at == end => Kind::Property,
        _ if word.starts_with(b"__") && word.ends_with(b"__") && word.len() > 4 && next != b'(' => {
            Kind::SpecialVariable
        }
        _ if is_builtin_type(word) && !(assigned && prev == Prev::Start) => Kind::Type,
        _ if is_screaming(word) => Kind::Constant,
        _ if is_capital(word) => Kind::Type,
        _ if next == b'(' => Kind::Function,
        _ => Kind::Variable,
    };
    lx.to(end, kind);
}

/// `match`, `case` and `type` start a statement only when the rest of the line fits.
fn is_soft_keyword(lx: &Lexer, word: &[u8], end: usize, next_at: usize) -> bool {
    let next = lx.at(next_at);

    match word {
        b"type" => next_at > end && starts_ident(next),
        b"match" | b"case" => {
            let block = lx.src[end..].iter().take(500).any(|byte| *byte == b':');
            let operand = !matches!(next, b'=' | b'.' | b',' | b')' | b':' | 0);
            next_at > end && operand && block
        }
        _ => false,
    }
}

fn keyword(word: &[u8]) -> Option<Prev> {
    let after = match word {
        b"and" | b"as" | b"assert" | b"await" | b"del" | b"elif" | b"except" | b"for" | b"from"
        | b"global" | b"if" | b"import" | b"in" | b"is" | b"lambda" | b"nonlocal" | b"not" | b"or"
        | b"raise" | b"return" | b"while" | b"with" | b"yield" | b"match" | b"case" => Prev::Op,
        b"async" | b"break" | b"continue" | b"else" | b"finally" | b"pass" | b"try" => Prev::Start,
        b"def" => Prev::Func,
        b"class" | b"type" => Prev::Type,
        _ => return None,
    };

    Some(after)
}

fn is_builtin_type(word: &[u8]) -> bool {
    matches!(
        word,
        b"int"
            | b"str"
            | b"float"
            | b"bool"
            | b"bytes"
            | b"bytearray"
            | b"list"
            | b"dict"
            | b"set"
            | b"frozenset"
            | b"tuple"
            | b"object"
            | b"complex"
            | b"type"
    )
}
