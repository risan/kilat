//! SQL, without the special rules of any one database.

use super::lexer::{Frame, Lexer, Mode, Prev, is_digit, is_space, lower, starts_ident};
use super::{Kind, Lang};
use memchr::memchr;

pub fn code(lx: &mut Lexer) {
    while lx.pos < lx.src.len() && lx.top.mode == Mode::Sql {
        let byte = lx.at(lx.pos);
        let next = lx.at(lx.pos + 1);

        match byte {
            _ if is_space(byte) => lx.spaces(),
            _ if starts_ident(byte) => word(lx),
            _ if is_digit(byte) => {
                lx.top.prev = Prev::Value;
                lx.number();
            }
            b'\'' | b'"' | b'`' => {
                let kind = quoted_kind(byte.into());
                lx.top.prev = Prev::Value;
                lx.take(1, kind);
                lx.push(Frame::new(Mode::SqlString, Lang::Sql).tag(byte.into()));
            }
            b'-' if next == b'-' => lx.line_comment(),
            b'#' if lx.at_line_start() => lx.line_comment(),
            b'/' if next == b'*' => {
                lx.take(2, Kind::Comment);
                lx.push(Frame::new(Mode::Comment, Lang::Sql));
            }
            b':' if next == b':' => {
                lx.top.prev = Prev::Op;
                lx.take(2, Kind::Operator);
            }
            b':' | b'@' | b'$' if starts_ident(next) || is_digit(next) => {
                lx.top.prev = Prev::Value;
                lx.to(lx.word_end(lx.pos + 1), Kind::Variable);
            }
            b'.' => {
                lx.top.prev = Prev::Dot;
                lx.take(1, Kind::Punctuation);
            }
            b'(' | b')' | b',' | b';' | b'[' | b']' | b'{' | b'}' => {
                lx.top.prev = Prev::Op;
                lx.take(1, Kind::Punctuation);
            }
            b'=' | b'<' | b'>' | b'!' | b'+' | b'-' | b'*' | b'/' | b'%' | b'|' | b'&' | b'^' | b'~'
            | b':' | b'?' | b'@' | b'$' => {
                lx.top.prev = Prev::Op;
                lx.take(1, Kind::Operator);
            }
            _ => lx.char(Kind::Text),
        }
    }
}

/// Only single quotes hold text; the others hold names.
fn quoted_kind(quote: u32) -> Kind {
    if quote == u32::from(b'\'') {
        Kind::String
    } else {
        Kind::Variable
    }
}

pub fn string(lx: &mut Lexer) {
    let kind = quoted_kind(lx.top.tag);
    let quote = lx.top.tag as u8;

    let Some(at) = memchr(quote, lx.rest()) else {
        lx.to(lx.src.len(), kind);
        return;
    };

    lx.take(at, kind);

    if lx.at(lx.pos + 1) == quote {
        lx.take(2, Kind::Escape);
    } else {
        lx.take(1, kind);
        lx.pop();
    }
}

fn word(lx: &mut Lexer) {
    let end = lx.word_end(lx.pos);
    let word = &lx.src[lx.pos..end];
    let next = lx.solid(end);
    let prev = lx.top.prev;
    let mut buffer = [0; 20];
    let lowered = lower(word, &mut buffer);
    lx.top.prev = Prev::Value;

    let kind = match lowered {
        _ if prev == Prev::Dot => {
            if next == b'(' {
                Kind::Function
            } else {
                Kind::Property
            }
        }
        b"true" | b"false" | b"null" => Kind::Constant,
        _ if is_type(lowered) => Kind::Type,
        b"from" | b"join" | b"into" | b"update" | b"table" | b"references" | b"view" => {
            lx.top.prev = Prev::Type;
            Kind::Keyword
        }
        b"if" | b"not" | b"exists" | b"only" => {
            // `CREATE TABLE IF NOT EXISTS name`
            lx.top.prev = prev;
            Kind::Keyword
        }
        _ if is_keyword(lowered) => Kind::Keyword,
        _ if prev == Prev::Type => Kind::Type,
        _ if next == b'(' => Kind::Function,
        _ => Kind::Variable,
    };
    lx.to(end, kind);
}

fn is_type(word: &[u8]) -> bool {
    matches!(
        word,
        b"int"
            | b"integer"
            | b"bigint"
            | b"smallint"
            | b"tinyint"
            | b"mediumint"
            | b"serial"
            | b"bigserial"
            | b"decimal"
            | b"numeric"
            | b"real"
            | b"float"
            | b"double"
            | b"money"
            | b"char"
            | b"varchar"
            | b"nvarchar"
            | b"nchar"
            | b"text"
            | b"ntext"
            | b"longtext"
            | b"mediumtext"
            | b"blob"
            | b"bytea"
            | b"boolean"
            | b"bool"
            | b"bit"
            | b"date"
            | b"datetime"
            | b"datetime2"
            | b"time"
            | b"timestamp"
            | b"timestamptz"
            | b"interval"
            | b"uuid"
            | b"uniqueidentifier"
            | b"json"
            | b"jsonb"
            | b"xml"
    )
}

fn is_keyword(word: &[u8]) -> bool {
    matches!(
        word,
        b"select"
            | b"where"
            | b"and"
            | b"or"
            | b"in"
            | b"is"
            | b"like"
            | b"ilike"
            | b"between"
            | b"as"
            | b"on"
            | b"using"
            | b"left"
            | b"right"
            | b"inner"
            | b"outer"
            | b"full"
            | b"cross"
            | b"natural"
            | b"lateral"
            | b"group"
            | b"by"
            | b"having"
            | b"order"
            | b"asc"
            | b"desc"
            | b"nulls"
            | b"first"
            | b"last"
            | b"limit"
            | b"offset"
            | b"fetch"
            | b"next"
            | b"rows"
            | b"row"
            | b"top"
            | b"union"
            | b"intersect"
            | b"except"
            | b"all"
            | b"any"
            | b"distinct"
            | b"case"
            | b"when"
            | b"then"
            | b"else"
            | b"end"
            | b"insert"
            | b"values"
            | b"set"
            | b"delete"
            | b"truncate"
            | b"merge"
            | b"create"
            | b"alter"
            | b"drop"
            | b"add"
            | b"column"
            | b"index"
            | b"unique"
            | b"primary"
            | b"foreign"
            | b"key"
            | b"constraint"
            | b"check"
            | b"default"
            | b"cascade"
            | b"restrict"
            | b"database"
            | b"schema"
            | b"sequence"
            | b"trigger"
            | b"function"
            | b"procedure"
            | b"returns"
            | b"return"
            | b"returning"
            | b"language"
            | b"begin"
            | b"commit"
            | b"rollback"
            | b"transaction"
            | b"declare"
            | b"exec"
            | b"execute"
            | b"call"
            | b"with"
            | b"recursive"
            | b"over"
            | b"partition"
            | b"window"
            | b"filter"
            | b"grant"
            | b"revoke"
            | b"to"
            | b"replace"
            | b"temporary"
            | b"temp"
            | b"auto_increment"
            | b"identity"
            | b"collate"
            | b"engine"
            | b"charset"
            | b"explain"
            | b"analyze"
            | b"conflict"
            | b"do"
            | b"nothing"
            | b"for"
            | b"each"
            | b"before"
            | b"after"
            | b"rename"
            | b"modify"
            | b"use"
            | b"go"
            | b"while"
            | b"loop"
            | b"materialized"
            | b"extension"
            | b"type"
            | b"enum"
    )
}
