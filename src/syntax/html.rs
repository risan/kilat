//! HTML, the template of Vue files, the text around PHP code with Blade directives, and XML.

use super::detect::by_tag;
use super::js::entity;
use super::lexer::{Frame, Lexer, Mode, Prev, Term, is_ident, is_space, starts_ident};
use super::{Kind, Lang};
use memchr::memchr;

// Flags of an `HtmlTag` frame.
const CLOSING: u8 = 1;
const SCRIPT: u8 = 2;
const STYLE: u8 = 4;
/// `<?xml ... ?>`
const INSTRUCTION: u8 = 8;
/// The attribute before the value is `lang` or `type`: it picks the language of the element.
const LANG_VALUE: u8 = 16;
/// The value of a Vue directive holds code.
const CODE_VALUE: u8 = 32;
/// The code of a directive just ended, its closing quote comes next.
const QUOTE_OPEN: u8 = 64;
const VALUE_NEXT: u8 = 128;

/// `{{-- --}}` instead of `<!-- -->`, in the tag of an `HtmlComment` frame.
const BLADE_COMMENT: u32 = 1;

pub fn text(lx: &mut Lexer) {
    let lang = lx.top.lang;
    let rest = lx.rest();
    let special = |byte: &u8| match *byte {
        b'<' | b'&' => true,
        b'{' | b'}' | b'!' => matches!(lang, Lang::Vue | Lang::Php),
        b'@' => lang == Lang::Php,
        _ => false,
    };
    lx.take(rest.iter().position(special).unwrap_or(rest.len()), Kind::Text);

    match lx.at(lx.pos) {
        b'<' => less(lx),
        b'&' => entity(lx),
        _ if hole(lx, Kind::Text) => {}
        _ if lx.pos < lx.src.len() => lx.take(1, Kind::Text),
        _ => {}
    }
}

/// The delimiters of `{{ }}`, `{!! !!}` and `@directive(...)`. False when there are none here.
fn hole(lx: &mut Lexer, around: Kind) -> bool {
    let lang = lx.top.lang;
    let rest = lx.rest();

    if rest.is_empty() || !matches!(lang, Lang::Vue | Lang::Php) {
        return false;
    }

    let blade = lang == Lang::Php;

    if blade && rest.starts_with(b"{{--") {
        lx.take(4, Kind::Comment);
        lx.push(Frame::new(Mode::HtmlComment, lang).tag(BLADE_COMMENT));
    } else if rest.starts_with(b"{{") {
        let inner = if blade { Lang::Php } else { Lang::TypeScript };
        lx.take(2, Kind::Punctuation);
        lx.push(Frame::base(inner).prev(Prev::Op).term(Term::Mustache));
    } else if blade && rest.starts_with(b"{!!") {
        lx.take(3, Kind::Punctuation);
        lx.push(Frame::base(Lang::Php).prev(Prev::Op).term(Term::Bang));
    } else if rest.starts_with(b"}}") {
        lx.take(2, Kind::Punctuation);
    } else if blade && rest.starts_with(b"!!}") {
        lx.take(3, Kind::Punctuation);
    } else if blade && rest[0] == b'@' && (lx.pos == 0 || !is_ident(lx.at(lx.pos - 1))) {
        return directive(lx, around);
    } else {
        return false;
    }

    true
}

fn directive(lx: &mut Lexer, around: Kind) -> bool {
    let end = lx.word_end(lx.pos + 1);
    let name = &lx.src[lx.pos + 1..end];

    if name.is_empty() {
        return false;
    }

    let arguments = lx.skip_spaces(end);

    if lx.at(arguments) == b'(' {
        lx.to(end, Kind::Keyword);
        lx.to(arguments, Kind::Text);
        lx.push(Frame::base(Lang::Php).term(Term::Arguments));
    } else if name == b"php" {
        lx.to(end, Kind::Keyword);
        lx.push(Frame::base(Lang::Php).term(Term::EndPhp));
    } else if around == Kind::Text && name[0].is_ascii_lowercase() && lx.at(end) != b'.' {
        lx.to(end, Kind::Keyword);
    } else {
        return false;
    }

    true
}

fn less(lx: &mut Lexer) {
    let lang = lx.top.lang;
    let next = lx.at(lx.pos + 1);
    let mut flags = 0;

    match next {
        b'!' if lx.starts_with(lx.pos, b"<!--") => {
            lx.take(4, Kind::Comment);
            lx.push(Frame::new(Mode::HtmlComment, lang));
            return;
        }
        b'!' if lx.starts_with(lx.pos, b"<![CDATA[") => {
            lx.take(9, Kind::Keyword);
            lx.push(Frame::new(Mode::HtmlCdata, lang));
            return;
        }
        b'!' | b'?' if starts_ident(lx.at(lx.pos + 2)) => {
            let end = lx.dashed_end(lx.pos + 2);
            lx.to(end, Kind::Keyword);
            flags = if next == b'?' { INSTRUCTION } else { 0 };
            lx.push(Frame::new(Mode::HtmlTag, lang).flags(flags));
            return;
        }
        b'/' if starts_ident(lx.at(lx.pos + 2)) => {
            lx.take(2, Kind::Punctuation);
            flags = CLOSING;
        }
        _ if starts_ident(next) => lx.take(1, Kind::Punctuation),
        _ => {
            lx.take(1, Kind::Text);
            return;
        }
    }

    let end = name_end(lx, lx.pos);
    let name = &lx.src[lx.pos..end];
    lx.to(end, Kind::Tag);

    if flags == 0 && !matches!(lang, Lang::Xml | Lang::Markdown) {
        if name.eq_ignore_ascii_case(b"script") {
            flags = SCRIPT;
        } else if name.eq_ignore_ascii_case(b"style") {
            flags = STYLE;
        }
    }

    let default = if flags == STYLE {
        Lang::Css
    } else {
        Lang::JavaScript
    };
    lx.push(Frame::new(Mode::HtmlTag, lang).flags(flags).tag(default as u32));
}

/// Element names may hold `-`, `:` and `.`.
fn name_end(lx: &Lexer, index: usize) -> usize {
    let mut end = index;

    while is_ident(lx.at(end)) || matches!(lx.at(end), b'-' | b':' | b'.') {
        end += 1;
    }

    end
}

/// Inside `<name ...>`, after the name.
pub fn tag(lx: &mut Lexer) {
    let byte = lx.at(lx.pos);
    let flags = lx.top.flags;

    match byte {
        _ if is_space(byte) => lx.spaces(),
        b'"' | b'\'' if flags & QUOTE_OPEN != 0 => {
            lx.top.flags &= !QUOTE_OPEN;
            lx.take(1, Kind::Punctuation);
        }
        b'"' | b'\'' => open_value(lx, byte),
        b'>' => {
            lx.take(1, Kind::Punctuation);
            close_tag(lx);
        }
        b'/' if lx.at(lx.pos + 1) == b'>' => {
            lx.take(2, Kind::Punctuation);
            lx.pop();
        }
        b'?' if flags & INSTRUCTION != 0 && lx.at(lx.pos + 1) == b'>' => {
            lx.take(2, Kind::Keyword);
            lx.pop();
        }
        b'=' => {
            lx.top.flags |= VALUE_NEXT;
            lx.take(1, Kind::Operator);
        }
        // The tag was never closed.
        b'<' => lx.pop(),
        _ if hole(lx, Kind::Attribute) => {}
        _ if flags & VALUE_NEXT != 0 => {
            let rest = lx.rest();
            let end = rest
                .iter()
                .position(|b| is_space(*b) || *b == b'>')
                .unwrap_or(rest.len());
            lx.top.flags &= !VALUE_NEXT;
            lx.take(end.max(1), Kind::String);
        }
        _ => attribute(lx),
    }
}

fn attribute(lx: &mut Lexer) {
    let rest = lx.rest();
    let ends = |byte: &u8| is_space(*byte) || matches!(*byte, b'=' | b'>' | b'"' | b'\'' | b'<' | b'/');
    let len = rest.iter().position(ends).unwrap_or(rest.len());

    if len == 0 {
        lx.take(1, Kind::Punctuation);
        return;
    }

    let name = &rest[..len];
    lx.top.flags &= !(LANG_VALUE | CODE_VALUE);

    if matches!(name, b"lang" | b"type") {
        lx.top.flags |= LANG_VALUE;
    } else if lx.top.lang == Lang::Vue && (matches!(name[0], b':' | b'@' | b'#') || name.starts_with(b"v-")) {
        lx.top.flags |= CODE_VALUE;
    }

    lx.take(len, Kind::Attribute);
}

fn open_value(lx: &mut Lexer, quote: u8) {
    let flags = lx.top.flags;
    lx.top.flags &= !(LANG_VALUE | CODE_VALUE | VALUE_NEXT);

    if flags & CODE_VALUE != 0 {
        let term = if quote == b'"' {
            Term::DoubleQuote
        } else {
            Term::SingleQuote
        };
        lx.take(1, Kind::Punctuation);
        lx.top.flags |= QUOTE_OPEN;
        lx.push(Frame::base(Lang::TypeScript).prev(Prev::Op).term(term));
        return;
    }

    if flags & LANG_VALUE != 0
        && flags & (SCRIPT | STYLE) != 0
        && let Some(end) = memchr(quote, &lx.src[lx.pos + 1..])
    {
        let value = &lx.src[lx.pos + 1..lx.pos + 1 + end];
        lx.top.tag = element_lang(value, flags & STYLE != 0) as u32;
    }

    lx.take(1, Kind::String);
    lx.push(Frame::new(Mode::HtmlValue, lx.top.lang).tag(quote.into()));
}

/// The language of a `<script>` or `<style>` with this `lang` or `type`.
fn element_lang(value: &[u8], style: bool) -> Lang {
    let value = String::from_utf8_lossy(value).to_ascii_lowercase();

    if style {
        return if matches!(value.as_str(), "scss" | "sass" | "less") {
            Lang::Scss
        } else {
            Lang::Css
        };
    }

    if value.contains("json") || matches!(value.as_str(), "importmap" | "speculationrules") {
        return Lang::Json;
    }

    if value.contains("template") || value.contains("html") {
        return Lang::Html;
    }

    match by_tag(value.trim_start_matches("text/")) {
        lang @ (Lang::TypeScript | Lang::Tsx | Lang::Jsx) => lang,
        _ => Lang::JavaScript,
    }
}

/// Leaves the tag and enters the code of `<script>` and `<style>`.
fn close_tag(lx: &mut Lexer) {
    let frame = lx.top;
    lx.pop();

    let term = match frame.flags & (SCRIPT | STYLE) {
        SCRIPT => Term::Script,
        STYLE => Term::Style,
        _ => return,
    };
    let langs = [
        Lang::JavaScript,
        Lang::TypeScript,
        Lang::Tsx,
        Lang::Jsx,
        Lang::Json,
        Lang::Html,
        Lang::Css,
        Lang::Scss,
    ];

    if let Some(lang) = langs.into_iter().find(|lang| *lang as u32 == frame.tag) {
        lx.push(Frame::base(lang).term(term));
    }
}

/// Inside a quoted attribute value; `tag` is the quote.
pub fn value(lx: &mut Lexer) {
    let quote = lx.top.tag as u8;
    let templated = matches!(lx.top.lang, Lang::Php);
    let rest = lx.rest();
    let special = |byte: &u8| {
        *byte == quote || *byte == b'&' || templated && matches!(*byte, b'{' | b'}' | b'!' | b'@')
    };
    lx.take(rest.iter().position(special).unwrap_or(rest.len()), Kind::String);

    match lx.at(lx.pos) {
        byte if byte == quote => {
            lx.take(1, Kind::String);
            lx.pop();
        }
        b'&' => {
            let end = lx.word_end(lx.pos + 1);
            let kind = if lx.at(end) == b';' {
                Kind::Escape
            } else {
                Kind::String
            };
            lx.to(end + usize::from(kind == Kind::Escape), kind);
        }
        _ if lx.pos == lx.src.len() => {}
        _ if hole(lx, Kind::String) => {}
        _ => lx.take(1, Kind::String),
    }
}

pub fn comment(lx: &mut Lexer) {
    let close: &[u8] = if lx.top.tag == BLADE_COMMENT {
        b"--}}"
    } else {
        b"-->"
    };
    close_at(lx, close, Kind::Comment, Kind::Comment);
}

pub fn cdata(lx: &mut Lexer) {
    close_at(lx, b"]]>", Kind::String, Kind::Keyword);
}

fn close_at(lx: &mut Lexer, close: &[u8], inside: Kind, delimiter: Kind) {
    let Some(at) = memchr::memmem::find(lx.rest(), close) else {
        lx.to(lx.src.len(), inside);
        return;
    };

    lx.take(at, inside);
    lx.take(close.len(), delimiter);
    lx.pop();
}
