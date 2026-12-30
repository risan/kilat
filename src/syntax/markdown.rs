//! Markdown. Fenced code and front matter are regions in their own language.

use super::detect::by_tag;
use super::lexer::{Frame, Lexer, Mode, Term, is_digit, is_ident, is_space, starts_ident};
use super::{Kind, Lang, html, js};
use memchr::{memchr, memchr_iter, memrchr};

/// Only the first line of a file can open front matter.
pub const FIRST_LINE: u8 = 1;

/// The line before is plain text, so that `---` below it makes it a heading.
const PARAGRAPH: u8 = 2;

/// How long the address of a link may be, so that long lines stay fast.
const MAX_ADDRESS: usize = 2000;

/// What a line starts with depends on the lines before, so this runs before anything else.
pub fn start_line(lx: &mut Lexer) {
    if lx.top.mode != Mode::Markdown {
        inside_block(lx);
        return;
    }

    let first = lx.top.flags & FIRST_LINE != 0;
    let below_text = lx.top.flags & PARAGRAPH != 0;
    let line = lx.src.trim_ascii_end();
    lx.top.flags = if is_paragraph(line) { PARAGRAPH } else { 0 };

    if below_text && line.len() > 1 && line.iter().all(|byte| *byte == b'-') {
        lx.to(lx.src.len(), Kind::Heading);
        return;
    }

    if first && matches!(line, b"---" | b"+++") {
        lx.to(lx.src.len(), Kind::Punctuation);
        let lang = if line == b"---" { Lang::Yaml } else { Lang::Toml };
        open_fence(lx, line[0], 3, lang);
        return;
    }

    let start = lx.skip_spaces(0);
    let mark = lx.at(start);

    if !matches!(mark, b'`' | b'~') {
        return;
    }

    let count = lx.src[start..].iter().take_while(|byte| **byte == mark).count();
    let info = &lx.src[start + count..];

    // "```code```" on one line is inline code.
    if count < 3 || mark == b'`' && info.contains(&b'`') {
        return;
    }

    let name = info.trim_ascii_start();
    let len = name
        .iter()
        .position(|b| is_space(*b) || matches!(*b, b'{' | b',' | b':'))
        .unwrap_or(name.len());
    let lang = by_tag(&String::from_utf8_lossy(&name[..len]));
    lx.to(start + count, Kind::Punctuation);
    lx.spaces();
    lx.to(lx.src.len(), Kind::Attribute);
    open_fence(lx, mark, count, lang);
}

/// Whether the line is text that is not in a list, a quote, a table or a block of HTML.
fn is_paragraph(line: &[u8]) -> bool {
    let Some(&first) = line.first() else {
        return false;
    };
    let gap = line.get(1).is_none_or(|byte| is_space(*byte));
    let digits = line.iter().take_while(|byte| is_digit(**byte)).count();

    let block = match first {
        b'#' | b'>' | b'|' | b'<' | b'`' | b'~' => true,
        b'-' | b'*' | b'+' => gap,
        _ => digits > 0 && matches!(line.get(digits), Some(b'.' | b')')),
    };
    !block && !is_space(first) && !is_rule(line)
}

fn open_fence(lx: &mut Lexer, mark: u8, count: usize, lang: Lang) {
    let count = count.min(255) as u32;
    lx.push(Frame::new(Mode::MarkdownFence, Lang::Markdown).tag(u32::from(mark) << 8 | count));
    lx.push(Frame::base(lang).term(Term::Fence));
}

/// Looks for the closing fence, or for the blank line that ends an open tag.
fn inside_block(lx: &mut Lexer) {
    let line = lx.src.trim_ascii();
    let fence = lx.frames().find(|frame| frame.mode == Mode::MarkdownFence);

    let Some(fence) = fence else {
        if line.is_empty() && lx.top.mode != Mode::HtmlComment {
            while lx.top.mode != Mode::Markdown && !lx.is_root() {
                lx.pop();
            }
        }

        return;
    };

    let mark = (fence.tag >> 8) as u8;
    let count = (fence.tag & 0xff) as usize;

    if line.len() < count || line.iter().any(|byte| *byte != mark) {
        return;
    }

    lx.to(lx.src.len(), Kind::Punctuation);

    while lx.top.mode != Mode::MarkdownFence && !lx.is_root() {
        lx.pop();
    }

    lx.pop();
}

pub fn text(lx: &mut Lexer) {
    if lx.pos == 0 && block_start(lx) {
        return;
    }

    let mut inline = std::mem::take(&mut lx.inline);
    inline.run(lx);
    lx.inline = inline;
}

/// Quotes, lists, headings and rules. True when that was the whole line.
fn block_start(lx: &mut Lexer) -> bool {
    // A rule is one mark, or what the line under the head of a table is made of, up to the end of
    // the line. `is_rule` at each mark of a list would read a long line once for each.
    let line = lx.src.trim_ascii_end();
    let tail =
        |part: &dyn Fn(u8) -> bool| line.len() - line.iter().rev().take_while(|byte| part(**byte)).count();
    let last = line.last().copied().unwrap_or_default();
    let one_mark = tail(&|byte| byte == last || is_space(byte));
    let table = tail(&|byte| matches!(byte, b'|' | b'-' | b':' | b' '));
    // Where the last of the two signs that such a line needs comes first.
    let needed = memrchr(b'|', line).min(memrchr(b'-', line));

    loop {
        lx.spaces();
        let byte = lx.at(lx.pos);
        let gap = lx.pos + 1 >= lx.src.len() || is_space(lx.at(lx.pos + 1));
        let may_be_rule = lx.pos >= one_mark || lx.pos >= table && needed.is_some_and(|at| lx.pos <= at);

        if may_be_rule && is_rule(lx.rest()) {
            let kind = if byte == b'=' {
                Kind::Heading
            } else {
                Kind::Punctuation
            };
            lx.to(lx.src.len(), kind);
            return true;
        }

        match byte {
            b'>' => lx.take(1, Kind::Punctuation),
            b'-' | b'*' | b'+' if gap => {
                lx.take(1, Kind::Punctuation);
                lx.spaces();

                if matches!(lx.rest(), [b'[', b' ' | b'x' | b'X', b']', ..]) {
                    lx.take(3, Kind::Constant);
                    return false;
                }
            }
            b'#' => {
                let count = lx.rest().iter().take_while(|byte| **byte == b'#').count();
                let end = lx.pos + count;

                if count > 6 || end < lx.src.len() && !is_space(lx.at(end)) {
                    return false;
                }

                lx.to(lx.src.len(), Kind::Heading);
                return true;
            }
            _ if is_digit(byte) => {
                let mut end = lx.pos;

                while is_digit(lx.at(end)) {
                    end += 1;
                }

                if matches!(lx.at(end), b'.' | b')') && is_space(lx.at(end + 1)) {
                    lx.to(end + 1, Kind::Punctuation);
                    continue;
                }

                return false;
            }
            _ => return false,
        }
    }
}

/// `---`, `***`, `===` below a heading, and `|---|:-:|` below the head of a table.
fn is_rule(line: &[u8]) -> bool {
    let line = line.trim_ascii_end();

    let Some(&first) = line.first() else {
        return false;
    };

    match first {
        b'-' | b'*' | b'_' | b'=' if line.iter().all(|byte| *byte == first || is_space(*byte)) => {
            line.len() >= 3 && line[..2] != [first, b' '] || line.len() >= 5
        }
        b'|' | b':' | b'-' => {
            line.contains(&b'|')
                && line.contains(&b'-')
                && line.iter().all(|byte| matches!(*byte, b'|' | b'-' | b':' | b' '))
        }
        _ => false,
    }
}

/// The state of the text between two block marks, which ends with the line. An HTML tag in it is
/// read by the HTML lexer, and what was searched before must not be searched again after it.
#[derive(Default)]
pub struct Inline {
    /// The character that opened `**strong**` or `__strong__`.
    strong: Option<u8>,
    emphasis: Option<u8>,
    table: Option<bool>,
    /// Runs of this many backticks, or of these stars, have no partner on the line.
    /// Without this a long line of openers would be searched once for each.
    lonely_ticks: u32,
    lonely_marks: u8,
    /// Where the next `]` and the next `>` are.
    bracket: usize,
    angle: usize,
    no_tag: bool,
}

impl Inline {
    fn run(&mut self, lx: &mut Lexer) {
        self.table
            .get_or_insert_with(|| lx.src.trim_ascii_start().starts_with(b"|"));

        while lx.pos < lx.src.len() && matches!(lx.top.mode, Mode::Markdown | Mode::MarkdownFence) {
            let rest = lx.rest();
            let special = |byte: &u8| {
                matches!(
                    *byte,
                    b'\\' | b'`' | b'*' | b'_' | b'[' | b']' | b'!' | b'<' | b'&' | b'|' | b'h' | b'~'
                )
            };
            lx.take(rest.iter().position(special).unwrap_or(rest.len()), self.kind());

            if lx.pos < lx.src.len() {
                self.special(lx);
            }
        }
    }

    fn kind(&self) -> Kind {
        if self.strong.is_some() {
            Kind::Strong
        } else if self.emphasis.is_some() {
            Kind::Emphasis
        } else {
            Kind::Text
        }
    }

    fn special(&mut self, lx: &mut Lexer) {
        let next = lx.at(lx.pos + 1);

        match lx.at(lx.pos) {
            b'\\' if next.is_ascii_punctuation() => lx.take(2, Kind::Escape),
            b'`' => self.code(lx),
            byte @ (b'*' | b'_') => self.mark(lx, byte),
            b'~' if next == b'~' => lx.take(2, Kind::Punctuation),
            b'!' if next == b'[' && self.is_link(lx, lx.pos + 1) => {
                lx.take(1, Kind::Punctuation);
                self.link(lx);
            }
            b'[' if next == b'!' && lx.at(lx.pos + 2) == b'[' => lx.take(1, Kind::Punctuation),
            b'[' if self.is_link(lx, lx.pos) => self.link(lx),
            b']' if next == b'(' => {
                lx.take(1, Kind::Punctuation);
                address(lx);
            }
            b'<' if starts_ident(next) || matches!(next, b'/' | b'!') => self.angle(lx),
            b'&' => js::entity(lx),
            b'|' if self.table == Some(true) => lx.take(1, Kind::Punctuation),
            b'h' if (lx.starts_with(lx.pos, b"http://") || lx.starts_with(lx.pos, b"https://"))
                && (lx.pos == 0 || !is_ident(lx.at(lx.pos - 1))) =>
            {
                let rest = lx.rest();
                let ends =
                    |byte: &u8| is_space(*byte) || matches!(*byte, b')' | b'>' | b'"' | b'|' | b'`' | b'*');
                lx.take(rest.iter().position(ends).unwrap_or(rest.len()), Kind::Link);
            }
            _ => lx.take(1, self.kind()),
        }
    }

    fn code(&mut self, lx: &mut Lexer) {
        let count = lx.rest().iter().take_while(|byte| **byte == b'`').count();
        let bit = 1u32.checked_shl(count as u32).unwrap_or(0);

        if bit != 0 && self.lonely_ticks & bit == 0 {
            let mut index = lx.pos + count;

            while let Some(at) = memchr(b'`', &lx.src[index..]) {
                index += at;
                let run = lx.src[index..].iter().take_while(|byte| **byte == b'`').count();
                index += run;

                if run == count {
                    lx.to(index, Kind::Code);
                    return;
                }
            }

            self.lonely_ticks |= bit;
        }

        lx.take(count, self.kind());
    }

    /// `*` and `_`, once for emphasis and twice for strong text.
    fn mark(&mut self, lx: &mut Lexer, byte: u8) {
        if self.strong == Some(byte) && closes(lx.src, lx.pos, byte, 2) {
            lx.take(2, Kind::Strong);
            self.strong = None;
            return;
        }

        if self.emphasis == Some(byte) && closes(lx.src, lx.pos, byte, 1) {
            lx.take(1, self.kind());
            self.emphasis = None;
            return;
        }

        let count = if lx.at(lx.pos + 1) == byte { 2 } else { 1 };
        let bit = count as u8 * if byte == b'*' { 1 } else { 4 };
        let after = lx.at(lx.pos + count);
        let inside_word = byte == b'_' && lx.pos > 0 && is_ident(lx.at(lx.pos - 1));
        let taken = if count == 2 {
            self.strong.is_some()
        } else {
            self.emphasis.is_some()
        };

        if taken || inside_word || after == 0 || is_space(after) || self.lonely_marks & bit != 0 {
            lx.take(count, self.kind());
            return;
        }

        let start = lx.pos + count + 1;
        let text = lx.src;
        let partner = start < text.len()
            && memchr_iter(byte, &text[start..]).any(|at| closes(text, start + at, byte, count));

        if !partner {
            self.lonely_marks |= bit;
            lx.take(count, self.kind());
            return;
        }

        if count == 2 {
            self.strong = Some(byte);
        } else {
            self.emphasis = Some(byte);
        }

        lx.take(count, self.kind());
    }

    /// Whether the bracket at `index` is the start of `[text](url)`, `[text][name]` or `[name]:`.
    fn is_link(&mut self, lx: &Lexer, index: usize) -> bool {
        if self.bracket <= index {
            self.bracket = memchr(b']', &lx.src[index..]).map_or(usize::MAX, |at| index + at);
        }

        self.bracket < lx.src.len()
            && (matches!(lx.at(self.bracket + 1), b'(' | b'[' | b':') || lx.at(index + 1) == b'^')
    }

    fn link(&mut self, lx: &mut Lexer) {
        lx.take(1, Kind::Punctuation);
        lx.to(self.bracket, Kind::Link);
        lx.take(1, Kind::Punctuation);

        match lx.at(lx.pos) {
            b'(' => address(lx),
            b':' => {
                lx.take(1, Kind::Punctuation);
                lx.spaces();
                let rest = lx.rest();
                lx.take(
                    rest.iter().position(|b| is_space(*b)).unwrap_or(rest.len()),
                    Kind::String,
                );
            }
            _ => {}
        }
    }

    /// `<https://...>` or HTML.
    fn angle(&mut self, lx: &mut Lexer) {
        let line_start = lx.at_line_start();

        if self.no_tag {
            lx.take(1, self.kind());
            return;
        }

        if self.angle <= lx.pos {
            self.angle = memchr(b'>', lx.rest()).map_or(usize::MAX, |at| lx.pos + at);
        }

        if self.angle == usize::MAX {
            self.no_tag = true;

            if line_start || lx.starts_with(lx.pos, b"<!--") {
                html::text(lx);
            } else {
                lx.take(1, self.kind());
            }

            return;
        }

        let at = self.angle - lx.pos;
        let inside = &lx.rest()[1..at];
        let mut start = inside.iter().take(MAX_ADDRESS);
        // The space first: a tag has one soon, and a long line may have very many tags.
        let one_word = !start.clone().any(|byte| is_space(*byte));

        if one_word && start.any(|byte| *byte == b'@' || *byte == b':') {
            lx.take(at + 1, Kind::Link);
        } else {
            html::text(lx);
        }
    }
}

fn closes(text: &[u8], index: usize, byte: u8, count: usize) -> bool {
    let run = text[index..]
        .iter()
        .take(count)
        .take_while(|found| **found == byte)
        .count();
    let after = text.get(index + count).copied().unwrap_or(b' ');

    run == count
        && index > 0
        && !is_space(text[index - 1])
        && (byte == b'*' || !is_ident(after) || after == byte)
}

/// `(url "title")`, with the position on the parenthesis.
fn address(lx: &mut Lexer) {
    let mut depth = 0;

    for (at, byte) in lx.rest().iter().take(MAX_ADDRESS).enumerate() {
        match byte {
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }

        if depth == 0 {
            lx.take(1, Kind::Punctuation);
            lx.take(at - 1, Kind::String);
            lx.take(1, Kind::Punctuation);
            return;
        }
    }

    lx.take(1, Kind::Punctuation);
}
