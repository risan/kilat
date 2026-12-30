//! Shell scripts, and close enough for a Dockerfile, a Makefile and ignore files.

use super::lexer::{Frame, Lexer, Mode, Prev, hash, is_digit, is_ident, is_space, starts_ident};
use super::{Kind, Lang};
use memchr::memchr;

/// `$(...)`: the matching parenthesis ends the frame.
const HOLE: u8 = 1;
/// `${...}`: the matching brace ends the frame.
const PARAMETER: u8 = 2;
/// After `for` or `case`: an `in` is still to come.
const IN_NEXT: u8 = 4;
/// The line ended in a backslash.
const CONTINUED: u8 = 8;

/// The name of the heredoc was in quotes: no variables in it.
const LITERAL: u8 = 1;

// Meaning of `prev` here: `Start` wants a command, `Value` an argument, `Let` is the value of
// an assignment, `Const` the names after `export`, `Case` the variable after `for`.

pub fn code(lx: &mut Lexer) {
    if lx.pos == 0 && lx.top.flags & PARAMETER == 0 {
        if lx.top.flags & CONTINUED == 0 {
            lx.top.prev = Prev::Start;
        }

        lx.top.flags &= !CONTINUED;
    }

    while lx.pos < lx.src.len() && lx.top.mode == Mode::Shell {
        let byte = lx.at(lx.pos);

        match byte {
            _ if is_space(byte) => {
                if lx.top.prev == Prev::Let {
                    lx.top.prev = Prev::Start;
                }

                lx.spaces();
            }
            b'#' if lx.top.flags & PARAMETER == 0 && (lx.pos == 0 || is_space(lx.at(lx.pos - 1))) => {
                lx.line_comment();
            }
            b'\'' => {
                argument(lx);
                lx.take(1, Kind::String);
                lx.push(Frame::new(Mode::ShellSingleQuoted, Lang::Shell));
            }
            b'"' => {
                argument(lx);
                lx.take(1, Kind::String);
                lx.push(Frame::new(Mode::ShellString, Lang::Shell));
            }
            b'$' => {
                argument(lx);
                dollar(lx, Kind::Operator);
            }
            b'\\' => {
                if lx.pos + 1 == lx.src.len() {
                    lx.top.flags |= CONTINUED;
                }

                lx.escape();
            }
            b'(' => {
                lx.top.open();
                lx.top.prev = Prev::Start;
                lx.take(1, Kind::Punctuation);
            }
            b')' => {
                lx.take(1, Kind::Punctuation);

                if lx.top.parens > 0 {
                    lx.top.close();
                    lx.top.prev = Prev::Value;
                } else if lx.top.flags & HOLE != 0 {
                    lx.pop();
                } else {
                    // The end of a pattern in `case`.
                    lx.top.prev = Prev::Start;
                }
            }
            b'}' if lx.top.flags & PARAMETER != 0 => {
                lx.take(1, Kind::Punctuation);
                lx.pop();
            }
            b'{' | b'}' => {
                lx.take(1, Kind::Punctuation);
                lx.top.prev = if byte == b'{' && lx.top.prev != Prev::Value {
                    Prev::Start
                } else {
                    Prev::Value
                };
            }
            b'[' | b']' => {
                argument(lx);
                lx.take(1, Kind::Punctuation);
            }
            b'|' | b'&' | b';' | b'`' => {
                lx.top.prev = Prev::Start;
                lx.take(
                    1,
                    if byte == b'`' {
                        Kind::Punctuation
                    } else {
                        Kind::Operator
                    },
                );
            }
            b'<' if lx.starts_with(lx.pos, b"<<") && lx.at(lx.pos + 2) != b'<' => open_heredoc(lx),
            b'<' if lx.starts_with(lx.pos, b"<<<") => lx.take(3, Kind::Operator),
            b'<' | b'>' | b'=' => lx.take(1, Kind::Operator),
            _ => word(lx),
        }
    }
}

/// A command may be a string or a variable; what follows are its arguments.
fn argument(lx: &mut Lexer) {
    if lx.top.prev == Prev::Start {
        lx.top.prev = Prev::Value;
    }
}

/// `$name`, `$1`, `$?`, `${...}`, `$(...)`, or a lonely dollar of the given kind.
fn dollar(lx: &mut Lexer, lonely: Kind) {
    let next = lx.at(lx.pos + 1);

    match next {
        // `$'a\n'` knows escapes, unlike other strings in single quotes.
        b'\'' if lonely == Kind::Operator => {
            lx.take(1, Kind::String);
            lx.quoted();
        }
        b'(' => {
            lx.take(2, Kind::Punctuation);
            lx.push(Frame::base(Lang::Shell).flags(HOLE));
        }
        b'{' => {
            lx.take(2, Kind::Punctuation);

            if matches!(lx.at(lx.pos), b'#' | b'!') {
                lx.take(1, Kind::Operator);
            }

            lx.to(lx.word_end(lx.pos), Kind::Variable);
            lx.push(Frame::base(Lang::Shell).flags(PARAMETER).prev(Prev::Value));
        }
        _ if starts_ident(next) => lx.to(lx.word_end(lx.pos + 1), Kind::Variable),
        _ if is_digit(next) || matches!(next, b'?' | b'@' | b'*' | b'#' | b'$' | b'!' | b'-') => {
            lx.take(2, Kind::Variable);
        }
        _ => lx.take(1, lonely),
    }
}

fn word(lx: &mut Lexer) {
    let start = lx.pos;
    let rest = lx.rest();
    let ends = |byte: &u8| {
        is_space(*byte)
            || matches!(
                *byte,
                b'|' | b'&'
                    | b';'
                    | b'('
                    | b')'
                    | b'<'
                    | b'>'
                    | b'"'
                    | b'\''
                    | b'`'
                    | b'$'
                    | b'\\'
                    | b'='
                    | b'{'
                    | b'}'
                    | b'['
                    | b']'
            )
    };
    let end = start + rest.iter().position(ends).unwrap_or(rest.len()).max(1);
    let word = &lx.src[start..end.min(lx.src.len())];
    let next = lx.at(end);
    let prev = lx.top.prev;
    let name = word.strip_suffix(b"+").unwrap_or(word);
    let assigns = next == b'=' && starts_ident(word[0]) && name.iter().all(|byte| is_ident(*byte));

    if assigns && matches!(prev, Prev::Start | Prev::Const) {
        lx.take(name.len(), Kind::Variable);
        lx.to(end + 1, Kind::Operator);
        lx.top.prev = if prev == Prev::Start { Prev::Let } else { prev };
        return;
    }

    if prev == Prev::Start {
        command(lx, word, end);
        return;
    }

    let kind = match word {
        b"in" if lx.top.flags & IN_NEXT != 0 && prev == Prev::Value => {
            lx.top.flags &= !IN_NEXT;
            Kind::Keyword
        }
        b"AS" => Kind::Keyword,
        _ if prev == Prev::Case => {
            lx.top.prev = Prev::Value;
            Kind::Variable
        }
        _ if prev == Prev::Func => {
            lx.top.prev = Prev::Value;
            Kind::Function
        }
        _ if word.iter().all(|byte| is_digit(*byte)) => Kind::Number,
        _ if word[0] == b'-' && word.len() > 1 => Kind::Attribute,
        _ if prev == Prev::Const && word.iter().all(|byte| is_ident(*byte)) => Kind::Variable,
        _ if prev == Prev::Let => Kind::String,
        _ if lx.top.flags & PARAMETER != 0 && word.iter().all(|byte| byte.is_ascii_punctuation()) => {
            Kind::Operator
        }
        _ => Kind::Text,
    };
    lx.to(end, kind);
}

fn command(lx: &mut Lexer, word: &[u8], end: usize) {
    let instruction = lx.at_line_start() && is_space(lx.at(end));
    lx.top.prev = Prev::Value;

    let after = match word {
        b"if" | b"then" | b"else" | b"elif" | b"do" | b"while" | b"until" | b"!" | b"time" => Prev::Start,
        b"fi" | b"done" | b"esac" | b"return" | b"exit" | b"break" | b"continue" | b"source" | b"in" => {
            Prev::Value
        }
        b"for" | b"select" => {
            lx.top.flags |= IN_NEXT;
            Prev::Case
        }
        b"case" => {
            lx.top.flags |= IN_NEXT;
            Prev::Value
        }
        b"function" => Prev::Func,
        b"export" | b"local" | b"declare" | b"readonly" | b"typeset" | b"unset" => Prev::Const,
        b"RUN" | b"CMD" | b"ENTRYPOINT" | b"ONBUILD" if instruction => Prev::Start,
        b"ENV" | b"ARG" | b"LABEL" if instruction => Prev::Const,
        b"FROM" | b"EXPOSE" | b"ADD" | b"COPY" | b"VOLUME" | b"USER" | b"WORKDIR" | b"STOPSIGNAL"
        | b"HEALTHCHECK" | b"SHELL" | b"MAINTAINER"
            if instruction =>
        {
            Prev::Value
        }
        _ => {
            // A pattern in `case` ends in a parenthesis that nobody opened.
            let pattern = lx.at(end) == b')' && lx.top.parens == 0 && lx.top.flags & HOLE == 0;
            let kind = match word {
                _ if pattern => Kind::String,
                _ if word.iter().all(|byte| is_digit(*byte)) => Kind::Number,
                _ if word[0].is_ascii_punctuation() && !matches!(word[0], b'.' | b'/' | b'_' | b'~') => {
                    Kind::Text
                }
                _ => Kind::Function,
            };
            lx.to(end, kind);
            return;
        }
    };
    lx.top.prev = after;
    lx.to(end, Kind::Keyword);
}

pub fn single_quoted(lx: &mut Lexer) {
    let Some(at) = memchr(b'\'', lx.rest()) else {
        lx.to(lx.src.len(), Kind::String);
        return;
    };

    lx.take(at + 1, Kind::String);
    lx.pop();
}

pub fn string(lx: &mut Lexer) {
    let rest = lx.rest();
    let special = |byte: &u8| matches!(*byte, b'"' | b'\\' | b'$');
    lx.take(rest.iter().position(special).unwrap_or(rest.len()), Kind::String);

    match lx.at(lx.pos) {
        b'"' => {
            lx.take(1, Kind::String);
            lx.pop();
        }
        b'\\' => lx.escape(),
        b'$' => dollar(lx, Kind::String),
        _ => {}
    }
}

/// `<<NAME`, `<<-NAME` or `<<'NAME'`: the text starts on the next line.
fn open_heredoc(lx: &mut Lexer) {
    lx.take(2, Kind::Operator);

    if lx.at(lx.pos) == b'-' {
        lx.take(1, Kind::Operator);
    }

    lx.spaces();
    let quote = lx.at(lx.pos);
    let quoted = matches!(quote, b'"' | b'\'' | b'\\');
    let start = lx.pos + usize::from(quoted);
    let end = lx.word_end(start);

    if end == start {
        return;
    }

    let name = hash(&lx.src[start..end]);
    let flags = if quoted { LITERAL } else { 0 };
    lx.heredoc = Some(Frame::new(Mode::ShellHeredoc, Lang::Shell).tag(name).flags(flags));
    lx.to(end + usize::from(quoted && quote != b'\\'), Kind::String);
    argument(lx);
}

pub fn heredoc(lx: &mut Lexer) {
    if lx.pos == 0 && hash(lx.src.trim_ascii()) == lx.top.tag {
        lx.to(lx.src.len(), Kind::String);
        lx.pop();
        return;
    }

    if lx.top.flags & LITERAL != 0 {
        lx.to(lx.src.len(), Kind::String);
        return;
    }

    let rest = lx.rest();
    let special = |byte: &u8| matches!(*byte, b'\\' | b'$');
    lx.take(rest.iter().position(special).unwrap_or(rest.len()), Kind::String);

    match lx.at(lx.pos) {
        b'\\' => lx.escape(),
        b'$' => dollar(lx, Kind::String),
        _ => {}
    }
}
