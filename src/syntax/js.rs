//! JavaScript, TypeScript and JSX.

use super::lexer::{Frame, Lexer, Mode, Prev, is_capital, is_digit, is_screaming, is_space, starts_ident};
use super::{Kind, Lang};
use memchr::{memchr, memchr3};

// The kind of brace a `Js` frame stands for, in the low bits of its flags.
const BASE: u8 = 0;
const BLOCK: u8 = 1;
const OBJECT: u8 = 2;
const CLASS: u8 = 3;
const ENUM: u8 = 4;
/// `${}` in a template or `{}` in JSX.
const HOLE: u8 = 5;
const BRACE: u8 = 7;

/// After `class` or `interface`: the next `{` opens its body.
const CLASS_NEXT: u8 = 8;
const ENUM_NEXT: u8 = 16;

// Flags of a `JsxTag` frame.
const CLOSING: u8 = 1;

/// How far a look ahead goes, so that long minified lines stay fast.
const AHEAD: usize = 200;

fn is_typed(lang: Lang) -> bool {
    matches!(lang, Lang::TypeScript | Lang::Tsx)
}

pub fn code(lx: &mut Lexer) {
    while lx.pos < lx.src.len() && lx.top.mode == Mode::Js {
        let byte = lx.at(lx.pos);

        match byte {
            _ if is_space(byte) => lx.spaces(),
            _ if starts_ident(byte) || byte == b'$' => word(lx),
            _ if is_digit(byte) => number(lx),
            b'.' => dot(lx),
            b'"' | b'\'' => string(lx),
            b'`' => {
                lx.top.prev = Prev::Value;
                lx.take(1, Kind::String);
                lx.push(Frame::new(Mode::JsTemplate, lx.top.lang));
            }
            b'/' => slash(lx),
            b'{' => open_brace(lx),
            b'}' => {
                if close_brace(lx) {
                    return;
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
            }
            b';' => {
                lx.top.prev = Prev::Start;
                lx.top.ternary = 0;
                lx.take(1, Kind::Punctuation);
            }
            b',' => {
                let member = lx.top.parens == 0 && matches!(lx.top.flags & BRACE, OBJECT | ENUM);
                lx.top.prev = if member { Prev::Start } else { Prev::Op };
                lx.take(1, Kind::Punctuation);
            }
            b'<' => less(lx),
            b'@' if starts_ident(lx.at(lx.pos + 1)) => decorator(lx),
            b'#' if starts_ident(lx.at(lx.pos + 1)) => private_name(lx),
            b'#' if lx.pos == 0 && lx.at(1) == b'!' => lx.line_comment(),
            _ => operator(lx, byte),
        }
    }
}

fn number(lx: &mut Lexer) {
    lx.top.prev = Prev::Value;
    lx.number();
}

/// A string is an object key when a colon follows.
fn string(lx: &mut Lexer) {
    let key = lx.top.prev == Prev::Start && lx.top.flags & BRACE == OBJECT && lx.top.parens == 0;
    lx.top.prev = Prev::Value;

    if key {
        let quote = lx.at(lx.pos);
        let end = memchr(quote, &lx.src[lx.pos + 1..]).map(|at| lx.pos + at + 2);

        if let Some(end) = end
            && lx.solid(end) == b':'
        {
            lx.to(end, Kind::Property);
            return;
        }
    }

    lx.quoted();
}

fn dot(lx: &mut Lexer) {
    if is_digit(lx.at(lx.pos + 1)) {
        number(lx);
    } else if lx.starts_with(lx.pos, b"...") {
        lx.top.prev = Prev::Op;
        lx.take(3, Kind::Operator);
    } else {
        lx.top.prev = Prev::Dot;
        lx.take(1, Kind::Punctuation);
    }
}

fn slash(lx: &mut Lexer) {
    match lx.at(lx.pos + 1) {
        b'/' => lx.line_comment(),
        b'*' => lx.open_comment(lx.top.lang),
        _ if lx.top.prev != Prev::Value && !lx.no_regex => {
            if let Some(end) = regex_end(lx) {
                lx.top.prev = Prev::Value;
                lx.to(end, Kind::Escape);
            } else {
                lx.no_regex = true;
                operator(lx, b'/');
            }
        }
        _ => operator(lx, b'/'),
    }
}

/// The end of the regular expression literal at the position, flags included.
fn regex_end(lx: &Lexer) -> Option<usize> {
    let mut index = lx.pos + 1;
    let mut in_class = false;

    while index < lx.src.len() {
        match lx.at(index) {
            b'\\' => index += 1,
            b'[' => in_class = true,
            b']' => in_class = false,
            b'/' if !in_class => return Some(lx.word_end(index + 1)),
            _ => {}
        }

        index += 1;
    }

    None
}

fn open_brace(lx: &mut Lexer) {
    // In `class A<T = {}> {` only the second brace opens the body.
    let default = lx.top.prev == Prev::Op;
    let kind = if lx.top.flags & CLASS_NEXT != 0 && !default {
        CLASS
    } else if lx.top.flags & ENUM_NEXT != 0 {
        ENUM
    } else if matches!(lx.top.prev, Prev::Start | Prev::Value | Prev::Arrow) {
        BLOCK
    } else {
        OBJECT
    };

    if kind != OBJECT {
        lx.top.flags &= BRACE;
    }

    lx.top.prev = if kind == OBJECT { Prev::Value } else { Prev::Start };
    lx.take(1, Kind::Punctuation);
    lx.push(Frame::new(Mode::Js, lx.top.lang).flags(kind));
}

/// True when the brace closed a hole, so that another mode goes on.
fn close_brace(lx: &mut Lexer) -> bool {
    lx.take(1, Kind::Punctuation);

    match lx.top.flags & BRACE {
        BASE => {
            lx.top.prev = Prev::Start;
            false
        }
        HOLE => {
            lx.pop();
            true
        }
        _ => {
            lx.pop();
            false
        }
    }
}

fn less(lx: &mut Lexer) {
    let next = lx.at(lx.pos + 1);
    let lang = lx.top.lang;

    if next == b'<' {
        lx.take(2, Kind::Operator);
        lx.top.prev = Prev::Op;
        return;
    }

    if lang != Lang::TypeScript
        && lx.top.prev != Prev::Value
        && (starts_ident(next) || next == b'>')
        && !is_generic_arrow(lx)
    {
        lx.top.prev = Prev::Value;
        lx.take(1, Kind::Punctuation);
        lx.push(Frame::new(Mode::JsxTag, lang));
        return;
    }

    // `Array<T>` against `a < b`.
    if is_typed(lang) && !is_space(next) && next != b'=' {
        lx.top.prev = Prev::Op;
        lx.take(1, Kind::Punctuation);
        return;
    }

    operator(lx, b'<');
}

/// `<T,>(x: T) => x`, `<T extends U>(...)` and the type `<T>(x: T) => T` in a TSX file.
fn is_generic_arrow(lx: &Lexer) -> bool {
    if lx.top.lang != Lang::Tsx {
        return false;
    }

    let end = lx.word_end(lx.pos + 1);
    let next = lx.skip_spaces(end);
    let capital = lx.at(lx.pos + 1).is_ascii_uppercase();

    lx.at(next) == b',' || lx.starts_with(next, b"extends ") || capital && lx.starts_with(next, b">(")
}

fn decorator(lx: &mut Lexer) {
    let mut end = lx.js_word_end(lx.pos + 1);

    while lx.at(end) == b'.' && starts_ident(lx.at(end + 1)) {
        end = lx.js_word_end(end + 1);
    }

    lx.to(end, Kind::Attribute);
    lx.top.prev = Prev::Start;
}

fn private_name(lx: &mut Lexer) {
    let end = lx.js_word_end(lx.pos + 1);
    let kind = if lx.solid(end) == b'(' {
        Kind::Function
    } else {
        Kind::Property
    };
    lx.to(end, kind);
    lx.top.prev = Prev::Value;
}

fn operator(lx: &mut Lexer, byte: u8) {
    let next = lx.at(lx.pos + 1);

    match byte {
        b'=' if next == b'>' => {
            lx.take(2, Kind::Operator);
            lx.top.prev = Prev::Arrow;
        }
        b'?' if next == b'.' && !is_digit(lx.at(lx.pos + 2)) => {
            lx.take(2, Kind::Operator);
            lx.top.prev = Prev::Dot;
        }
        b'?' if next == b'?' => {
            lx.take(2, Kind::Operator);
            lx.top.prev = Prev::Op;
        }
        b'?' => {
            // `name?: Type` and `name?)` are optional names, not conditions.
            if !matches!(next, b':' | b')' | b',') {
                lx.top.ternary = lx.top.ternary.saturating_add(1);
            }

            lx.take(1, Kind::Operator);
            lx.top.prev = Prev::Op;
        }
        b':' => {
            let kind = if lx.top.ternary > 0 {
                Kind::Operator
            } else {
                Kind::Punctuation
            };
            lx.top.ternary = lx.top.ternary.saturating_sub(1);
            lx.take(1, kind);
            lx.top.prev = Prev::Op;
        }
        b'+' | b'-' if next == byte => {
            // `a++ / 2` still divides.
            lx.take(2, Kind::Operator);

            if lx.top.prev != Prev::Value {
                lx.top.prev = Prev::Op;
            }
        }
        b'!' if lx.top.prev == Prev::Value && next != b'=' => lx.take(1, Kind::Operator),
        b'>' if is_typed(lx.top.lang) && lx.pos > 0 && !is_space(lx.at(lx.pos - 1)) && next != b'=' => {
            lx.take(1, Kind::Punctuation);
            lx.top.prev = Prev::Value;
        }
        b'=' | b'+' | b'-' | b'*' | b'%' | b'&' | b'|' | b'^' | b'!' | b'~' | b'<' | b'>' | b'/' => {
            lx.take(1, Kind::Operator);
            lx.top.prev = Prev::Op;
        }
        _ => lx.char(Kind::Text),
    }
}

fn word(lx: &mut Lexer) {
    let start = lx.pos;
    let end = lx.js_word_end(start);
    let word = &lx.src[start..end];
    let next_at = lx.skip_spaces(end);
    let next = lx.at(next_at);
    let brace = lx.top.flags & BRACE;
    let outside_parens = lx.top.parens == 0;

    // A new line starts a new statement when semicolons are left out.
    if lx.top.prev == Prev::Value && outside_parens && lx.at_line_start() {
        lx.top.prev = Prev::Start;
    }

    let prev = lx.top.prev;

    if prev == Prev::Dot {
        let kind = match next {
            b'(' => Kind::Function,
            b'<' if is_generic_call(lx, end) => Kind::Function,
            _ if is_screaming(word) => Kind::Constant,
            _ if is_capital(word) => Kind::Type,
            _ => Kind::Property,
        };
        lx.to(end, kind);
        lx.top.prev = Prev::Value;
        return;
    }

    let member = prev == Prev::Start && outside_parens && matches!(brace, OBJECT | CLASS);

    if brace == ENUM && outside_parens && prev == Prev::Start {
        lx.to(end, Kind::Constant);
        lx.top.prev = Prev::Value;
        return;
    }

    if member && is_member_name(lx, word, end, next_at) {
        let kind = match next {
            b'(' | b'<' => Kind::Function,
            b'=' | b':' if is_function(lx, next_at + 1) => Kind::Function,
            _ => Kind::Property,
        };
        lx.to(end, kind);
        lx.top.prev = Prev::Value;
        return;
    }

    if let Some(after) = keyword(word) {
        match word {
            b"void" if is_typed(lx.top.lang) && !starts_ident(next) && !is_digit(next) && next != b'(' => {
                lx.to(end, Kind::Type);
                lx.top.prev = Prev::Value;
                return;
            }
            b"class" => lx.top.flags |= CLASS_NEXT,
            b"this" | b"super" => {
                lx.to(end, Kind::SpecialVariable);
                lx.top.prev = after;
                return;
            }
            b"true" | b"false" | b"null" | b"undefined" | b"NaN" | b"Infinity" => {
                lx.to(end, Kind::Constant);
                lx.top.prev = after;
                return;
            }
            _ => {}
        }

        lx.to(end, Kind::Keyword);
        lx.top.prev = after;
        return;
    }

    if let Some(after) = contextual_keyword(lx, word, end, next_at) {
        lx.to(end, Kind::Keyword);
        lx.top.prev = after;
        return;
    }

    let typed = is_typed(lx.top.lang);

    let kind = match prev {
        Prev::Func => Kind::Function,
        Prev::Type if next != b'.' => Kind::Type,
        Prev::Let if is_function_binding(lx, next_at) => Kind::Function,
        _ if matches!(next, b'(' | b'`') => Kind::Function,
        _ if next == b'?' && lx.starts_with(next_at, b"?.(") => Kind::Function,
        _ if typed && next == b'<' && is_generic_call(lx, end) => Kind::Function,
        // `FC<Props>` and `JSX.Element` are types, `MAX_SIZE.x` is not.
        _ if is_screaming(word) && (!matches!(next, b'<' | b'.') || word.contains(&b'_')) => Kind::Constant,
        _ if is_capital(word) => Kind::Type,
        _ if typed && is_builtin_type(lx, word, next) => Kind::Type,
        _ if next == b':' && is_key(lx, prev) => Kind::Property,
        _ => Kind::Variable,
    };
    lx.to(end, kind);
    lx.top.prev = Prev::Value;
}

/// Whether this word names a key, a field or a method instead of being a value or a keyword.
fn is_member_name(lx: &Lexer, word: &[u8], end: usize, next_at: usize) -> bool {
    let class = lx.top.flags & BRACE == CLASS;

    match lx.at(next_at) {
        b':' => true,
        b'?' => matches!(lx.at(next_at + 1), b':' | b'('),
        b'!' => class && lx.at(next_at + 1) == b':',
        // `if (` here means that a block was taken for an object.
        b'(' => !matches!(
            word,
            b"if" | b"for" | b"while" | b"switch" | b"return" | b"function" | b"await"
        ),
        b'<' => is_typed(lx.top.lang) && end == next_at,
        b'=' => class && lx.at(next_at + 1) != b'=',
        b';' => class,
        0 => class && keyword(word).is_none(),
        _ => false,
    }
}

fn is_key(lx: &Lexer, prev: Prev) -> bool {
    lx.top.parens == 0
        && lx.top.ternary == 0
        && !matches!(prev, Prev::Let | Prev::Case)
        && lx.top.flags & BRACE != BASE
}

/// Reserved words, and what they leave behind.
fn keyword(word: &[u8]) -> Option<Prev> {
    if word.len() < 2 || word.len() > 10 {
        return None;
    }

    let after = match word {
        b"if" | b"for" | b"while" | b"do" | b"else" | b"try" | b"finally" | b"catch" | b"with"
        | b"switch" | b"break" | b"continue" | b"debugger" => Prev::Start,
        b"return" | b"throw" | b"typeof" | b"delete" | b"void" | b"in" | b"instanceof" | b"await"
        | b"yield" | b"default" => Prev::Op,
        b"import" | b"export" => Prev::Import,
        b"function" => Prev::Func,
        b"class" | b"new" | b"extends" => Prev::Type,
        b"const" | b"let" | b"var" => Prev::Let,
        b"case" => Prev::Case,
        b"this" | b"super" | b"true" | b"false" | b"null" | b"undefined" | b"NaN" | b"Infinity" => {
            Prev::Value
        }
        _ => return None,
    };

    Some(after)
}

/// Words that are keywords only in some places: `type X = ...` but `type = 1`.
fn contextual_keyword(lx: &mut Lexer, word: &[u8], end: usize, next_at: usize) -> Option<Prev> {
    let next = lx.at(next_at);
    let spaced = next_at > end;
    let name_next = spaced && (starts_ident(next) || next == b'$');
    let starts = matches!(lx.top.prev, Prev::Start | Prev::Import);
    let after_value = lx.top.prev == Prev::Value && spaced;
    let typed = is_typed(lx.top.lang);

    match word {
        b"async" if name_next || next == b'(' && spaced => {
            // `async delete() {}` in a class names a method, whatever the word is.
            let member = matches!(lx.top.flags & BRACE, OBJECT | CLASS) && lx.top.parens == 0;
            let method = member && lx.top.prev == Prev::Start && !lx.starts_with(next_at, b"function");
            return Some(if method { Prev::Start } else { Prev::Op });
        }
        b"of" if after_value && !matches!(next, b',' | b')' | b';' | b'=' | b'.' | b':' | 0) => {
            return Some(Prev::Op);
        }
        b"from" if matches!(next, b'"' | b'\'') => return Some(Prev::Op),
        b"as" if !typed && name_next && matches!(lx.top.prev, Prev::Value | Prev::Op) => {
            return Some(Prev::Op);
        }
        b"static" if starts && (name_next || matches!(next, b'{' | b'#' | b'[' | b'*')) => {
            return Some(Prev::Start);
        }
        b"get" | b"set" if starts && (name_next || matches!(next, b'#' | b'[') && spaced) => {
            return Some(Prev::Start);
        }
        _ => {}
    }

    if !typed {
        return None;
    }

    match word {
        b"interface" if starts && name_next => {
            lx.top.flags |= CLASS_NEXT;
            Some(Prev::Type)
        }
        b"enum" if name_next => {
            lx.top.flags |= ENUM_NEXT;
            Some(Prev::Type)
        }
        b"type" if (starts || lx.top.prev == Prev::Op) && name_next => {
            // `import { type Foo }` and `import type { Foo }` have no name to define.
            Some(Prev::Type)
        }
        b"type" if lx.top.prev == Prev::Import && matches!(next, b'{' | b'*') => Some(Prev::Import),
        b"namespace" | b"module" if starts && spaced && (name_next || matches!(next, b'"' | b'\'')) => {
            Some(Prev::Type)
        }
        b"declare" | b"abstract" | b"public" | b"private" | b"protected" | b"readonly" | b"override"
        | b"accessor"
            if name_next || matches!(next, b'[' | b'#' | b'{') && spaced =>
        {
            Some(Prev::Start)
        }
        b"implements" if name_next => Some(Prev::Type),
        b"as" | b"satisfies" if after_value => Some(Prev::Op),
        b"is" if after_value && name_next => Some(Prev::Op),
        b"keyof" | b"infer" | b"unique" | b"asserts" if name_next => Some(Prev::Op),
        _ => None,
    }
}

fn is_builtin_type(lx: &Lexer, word: &[u8], next: u8) -> bool {
    match word {
        b"string" | b"number" | b"boolean" | b"never" | b"unknown" | b"any" | b"bigint" => {
            !matches!(next, b':' | b'.' | b'(') && lx.top.prev != Prev::Let
        }
        b"object" | b"symbol" => {
            let before = lx.src[..lx.pos].trim_ascii_end();
            matches!(before.last(), Some(b':' | b'|' | b'&' | b'<')) || before.ends_with(b" as")
        }
        _ => false,
    }
}

/// After the name in `const name = ...` or `const name: Type = ...`.
fn is_function_binding(lx: &Lexer, next_at: usize) -> bool {
    match lx.at(next_at) {
        b'=' => is_function(lx, next_at + 1),
        b':' => {
            let end = lx.src.len().min(next_at + AHEAD);
            let text = &lx.src[next_at..end];

            text.windows(3)
                .position(|bytes| bytes == b" = ")
                .is_some_and(|at| is_function(lx, next_at + at + 3))
        }
        _ => false,
    }
}

/// Whether the value at `index` is a function, as far as this line tells.
fn is_function(lx: &Lexer, index: usize) -> bool {
    let mut index = lx.skip_spaces(index);
    let is_async = lx.starts_with(index, b"async") && matches!(lx.at(index + 5), b' ' | b'(' | b'<');

    if is_async {
        index = lx.skip_spaces(index + 5);
    }

    let first = lx.at(index);

    if starts_ident(first) || first == b'$' {
        let end = lx.js_word_end(index);
        return &lx.src[index..end] == b"function" || lx.starts_with(lx.skip_spaces(end), b"=>");
    }

    if first == b'<' {
        let Some(end) = matching(lx, index, b'<', b'>') else {
            return false;
        };
        index = end;
    }

    if lx.at(index) != b'(' {
        return false;
    }

    let Some(end) = matching(lx, index, b'(', b')') else {
        // `const a = async (` or `const A = ({` with the parameters on the next lines.
        return is_async || lx.starts_with(index, b"({") && lx.skip_spaces(index + 2) == lx.src.len();
    };
    let next = lx.skip_spaces(end);

    if lx.starts_with(next, b"=>") {
        return true;
    }

    let limit = lx.src.len().min(next + AHEAD);

    lx.at(next) == b':' && is_typed(lx.top.lang) && lx.src[next..limit].windows(2).any(|bytes| bytes == b"=>")
}

/// The index after the bracket that closes the one at `index`, if it is near.
fn matching(lx: &Lexer, index: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0;

    for (at, &byte) in lx.src[index..].iter().take(AHEAD).enumerate() {
        if byte == open {
            depth += 1;
        } else if byte == close {
            depth -= 1;

            if depth == 0 {
                return Some(index + at + 1);
            }
        }
    }

    None
}

/// `name<Type>(`
fn is_generic_call(lx: &Lexer, index: usize) -> bool {
    is_typed(lx.top.lang)
        && lx.at(index) == b'<'
        && !is_space(lx.at(index + 1))
        && matching(lx, index, b'<', b'>').is_some_and(|end| lx.at(end) == b'(')
}

pub fn template(lx: &mut Lexer) {
    let Some(at) = memchr3(b'`', b'$', b'\\', lx.rest()) else {
        lx.to(lx.src.len(), Kind::String);
        return;
    };

    lx.take(at, Kind::String);

    match lx.at(lx.pos) {
        b'`' => {
            lx.take(1, Kind::String);
            lx.pop();
        }
        b'\\' => lx.escape(),
        _ if lx.at(lx.pos + 1) == b'{' => {
            lx.take(2, Kind::Punctuation);
            lx.push(Frame::new(Mode::Js, lx.top.lang).flags(HOLE).prev(Prev::Op));
        }
        _ => lx.take(1, Kind::String),
    }
}

/// Inside `<name ...>`. The name is still to come while `prev` is `Start`.
pub fn jsx_tag(lx: &mut Lexer) {
    let byte = lx.at(lx.pos);

    match byte {
        _ if is_space(byte) => lx.spaces(),
        _ if starts_ident(byte) || byte == b'$' => {
            let mut end = lx.dashed_end(lx.js_word_end(lx.pos));

            while matches!(lx.at(end), b'.' | b':') && starts_ident(lx.at(end + 1)) {
                end = lx.dashed_end(end + 1);
            }

            let kind = if lx.top.prev == Prev::Start {
                Kind::Tag
            } else {
                Kind::Attribute
            };
            lx.to(end, kind);
            lx.top.prev = Prev::Value;
        }
        b'>' => {
            lx.take(1, Kind::Punctuation);

            if lx.top.flags & CLOSING != 0 {
                lx.pop();
            } else {
                lx.top = Frame::new(Mode::JsxText, lx.top.lang);
            }
        }
        b'/' if lx.at(lx.pos + 1) == b'>' => {
            lx.take(2, Kind::Punctuation);
            lx.pop();
        }
        b'/' if lx.at(lx.pos + 1) == b'*' => lx.open_comment(lx.top.lang),
        b'/' if lx.at(lx.pos + 1) == b'/' => lx.line_comment(),
        b'=' => lx.take(1, Kind::Operator),
        b'"' | b'\'' => {
            lx.take(1, Kind::String);
            lx.push(Frame::new(Mode::JsxString, lx.top.lang).tag(byte.into()));
        }
        b'{' => {
            lx.take(1, Kind::Punctuation);
            lx.push(Frame::new(Mode::Js, lx.top.lang).flags(HOLE).prev(Prev::Op));
        }
        // Not JSX after all, or a tag that is being typed.
        b';' | b')' => lx.pop(),
        _ => lx.char(Kind::Punctuation),
    }
}

pub fn jsx_string(lx: &mut Lexer) {
    let Some(at) = memchr(lx.top.tag as u8, lx.rest()) else {
        lx.to(lx.src.len(), Kind::String);
        return;
    };

    lx.take(at + 1, Kind::String);
    lx.pop();
}

pub fn jsx_text(lx: &mut Lexer) {
    let Some(at) = memchr3(b'<', b'{', b'&', lx.rest()) else {
        lx.to(lx.src.len(), Kind::Text);
        return;
    };

    lx.take(at, Kind::Text);

    match lx.at(lx.pos) {
        b'{' => {
            lx.take(1, Kind::Punctuation);
            lx.push(Frame::new(Mode::Js, lx.top.lang).flags(HOLE).prev(Prev::Op));
        }
        b'&' => entity(lx),
        _ if lx.at(lx.pos + 1) == b'/' => {
            lx.take(2, Kind::Punctuation);
            lx.top = Frame::new(Mode::JsxTag, lx.top.lang).flags(CLOSING);
        }
        _ => {
            lx.take(1, Kind::Punctuation);
            lx.push(Frame::new(Mode::JsxTag, lx.top.lang));
        }
    }
}

/// `&amp;`, or just an ampersand.
pub fn entity(lx: &mut Lexer) {
    let start = lx.pos + 1 + usize::from(lx.at(lx.pos + 1) == b'#');
    let end = lx.word_end(start);

    if end > start && lx.at(end) == b';' {
        lx.to(end + 1, Kind::Escape);
    } else {
        lx.take(1, Kind::Text);
    }
}
