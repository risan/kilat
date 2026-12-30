//! One lexer for many languages: each is a table of words, comments and strings. It knows less
//! about a language than a lexer of its own, but it never leaves one as plain text.

use super::lexer::{
    Frame, Lexer, Mode, Prev, is_capital, is_digit, is_screaming, is_space, lower, starts_ident,
};
use super::{Kind, Lang};
use memchr::memchr;

struct Rules {
    line_comments: &'static [&'static str],
    /// Strings and block comments. The first that fits wins, so the longer openings come first.
    blocks: &'static [Block],
    /// Sorted, because words are looked up with a binary search.
    keywords: &'static [&'static str],
    types: &'static [&'static str],
    constants: &'static [&'static str],
    specials: &'static [&'static str],
    flags: u16,
}

struct Block {
    open: &'static str,
    close: &'static str,
    kind: Kind,
    escape: u8,
    /// What starts code inside of the string, such as `${`.
    hole: &'static str,
    flags: u16,
}

/// The block goes on over the end of the line.
const LINES: u16 = 1;
/// The closing quote twice stands for the quote itself.
const DOUBLED: u16 = 2;
/// `$name` inside of the string.
const DOLLAR_NAMES: u16 = 4;

/// Keywords in any case.
const ANY_CASE: u16 = 1;
/// `#include`, `#if`
const PREPROCESSOR: u16 = 2;
/// `@Name` is an annotation.
const ANNOTATIONS: u16 = 4;
/// `[Name(...)]` at the start of a line is an attribute.
const ATTRIBUTES: u16 = 8;
/// `Name(...)` makes a value of the type `Name`.
const TYPE_CALLS: u16 = 16;
/// `$name`
const DOLLARS: u16 = 32;
/// `@name` is a field and `:name` a constant.
const SYMBOLS: u16 = 64;
/// `Get-Item` is one name, `-Path` an option and `[int]` a type.
const DASHES: u16 = 128;
/// `%NAME%` and `:label`
const PERCENTS: u16 = 256;
/// `name = value` sets a property.
const SETTINGS: u16 = 512;
/// Block comments may contain others.
const NESTED: u16 = 1024;
/// `#` starts a comment also right behind a word.
const HASHES: u16 = 2048;
/// The keywords are commands at the start of a line.
const COMMANDS: u16 = 4096;

impl Block {
    /// `=begin` and `=end` of Ruby count only at the start of a line.
    fn counts_at(&self, pos: usize) -> bool {
        pos == 0 || !self.open.starts_with('=')
    }
}

const fn string(open: &'static str, close: &'static str) -> Block {
    Block {
        open,
        close,
        kind: Kind::String,
        escape: b'\\',
        hole: "",
        flags: 0,
    }
}

const fn comment(open: &'static str, close: &'static str) -> Block {
    Block {
        kind: Kind::Comment,
        escape: 0,
        flags: LINES,
        ..string(open, close)
    }
}

const fn lines(open: &'static str, close: &'static str) -> Block {
    Block {
        escape: 0,
        flags: LINES,
        ..string(open, close)
    }
}

const NOTHING: Rules = Rules {
    line_comments: &["//"],
    blocks: &[string("\"", "\""), string("'", "'")],
    keywords: &[],
    types: &[],
    constants: &["false", "null", "true"],
    specials: &["super", "this"],
    flags: 0,
};

const C_BLOCKS: &[Block] = &[
    comment("/*", "*/"),
    lines("R\"(", ")\""),
    string("\"", "\""),
    string("'", "'"),
];

#[rustfmt::skip]
const C_TYPES: &[&str] = &[
    "auto", "bool", "char", "char16_t", "char32_t", "char8_t", "double", "float", "int", "int16_t",
    "int32_t", "int64_t", "int8_t", "intptr_t", "long", "ptrdiff_t", "short", "signed", "size_t", "ssize_t",
    "uint16_t", "uint32_t", "uint64_t", "uint8_t", "uintptr_t", "unsigned", "void", "wchar_t",
];

#[rustfmt::skip]
static C: Rules = Rules {
    blocks: C_BLOCKS,
    keywords: &[
        "break", "case", "const", "continue", "default", "do", "else", "enum", "extern", "for", "goto", "if",
        "inline", "register", "restrict", "return", "sizeof", "static", "struct", "switch", "typedef",
        "union", "volatile", "while",
    ],
    types: C_TYPES,
    constants: &["NULL", "false", "true"],
    specials: &[],
    flags: PREPROCESSOR,
    ..NOTHING
};

#[rustfmt::skip]
static CPP: Rules = Rules {
    blocks: C_BLOCKS,
    keywords: &[
        "alignas", "alignof", "and", "break", "case", "catch", "class", "co_await", "co_return", "co_yield",
        "concept", "const", "const_cast", "consteval", "constexpr", "constinit", "continue", "decltype",
        "default", "delete", "do", "dynamic_cast", "else", "enum", "explicit", "export", "extern", "final",
        "for", "friend", "goto", "if", "inline", "mutable", "namespace", "new", "noexcept", "not",
        "operator", "or", "override", "private", "protected", "public", "register", "reinterpret_cast",
        "requires", "return", "sizeof", "static", "static_assert", "static_cast", "struct", "switch",
        "template", "thread_local", "throw", "try", "typedef", "typeid", "typename", "union", "using",
        "virtual", "volatile", "while",
    ],
    types: C_TYPES,
    constants: &["NULL", "false", "nullptr", "true"],
    specials: &["this"],
    flags: PREPROCESSOR | ATTRIBUTES,
    ..NOTHING
};

/// `$"{name}"`, with or without the `@` that lets it go over the end of the line.
const fn interpolated(open: &'static str, escape: u8, flags: u16) -> Block {
    Block {
        escape,
        hole: "{",
        flags,
        ..string(open, "\"")
    }
}

#[rustfmt::skip]
static CSHARP: Rules = Rules {
    blocks: &[
        comment("/*", "*/"),
        Block {
            hole: "{",
            ..lines("$\"\"\"", "\"\"\"")
        },
        lines("\"\"\"", "\"\"\""),
        interpolated("$@\"", 0, LINES | DOUBLED),
        interpolated("@$\"", 0, LINES | DOUBLED),
        interpolated("$\"", b'\\', 0),
        Block {
            flags: LINES | DOUBLED,
            ..lines("@\"", "\"")
        },
        string("\"", "\""),
        string("'", "'"),
    ],
    keywords: &[
        "abstract", "and", "as", "async", "await", "base", "break", "case", "catch", "checked", "class",
        "const", "continue", "default", "delegate", "do", "else", "enum", "event", "explicit", "extern",
        "finally", "fixed", "for", "foreach", "get", "goto", "if", "implicit", "in", "init", "interface",
        "internal", "is", "lock", "nameof", "namespace", "new", "not", "operator", "or", "out", "override",
        "params", "partial", "private", "protected", "public", "readonly", "record", "ref", "required",
        "return", "sealed", "set", "sizeof", "stackalloc", "static", "struct", "switch", "throw", "try",
        "typeof", "unchecked", "unsafe", "using", "virtual", "volatile", "when", "where", "while", "with",
        "yield",
    ],
    types: &[
        "bool", "byte", "char", "decimal", "double", "dynamic", "float", "int", "long", "nint", "nuint",
        "object", "sbyte", "short", "string", "uint", "ulong", "ushort", "var", "void",
    ],
    specials: &["base", "this"],
    flags: PREPROCESSOR | ATTRIBUTES,
    ..NOTHING
};

#[rustfmt::skip]
static JAVA: Rules = Rules {
    blocks: &[
        comment("/*", "*/"),
        Block {
            escape: b'\\',
            ..lines("\"\"\"", "\"\"\"")
        },
        string("\"", "\""),
        string("'", "'"),
    ],
    keywords: &[
        "abstract", "assert", "break", "case", "catch", "class", "const", "continue", "default", "do",
        "else", "enum", "extends", "final", "finally", "for", "goto", "if", "implements", "import",
        "instanceof", "interface", "native", "new", "package", "permits", "private", "protected", "public",
        "record", "return", "sealed", "static", "strictfp", "switch", "synchronized", "throw", "throws",
        "transient", "try", "volatile", "when", "while", "yield",
    ],
    types: &[
        "boolean", "byte", "char", "double", "float", "int", "long", "short", "var", "void",
    ],
    flags: ANNOTATIONS,
    ..NOTHING
};

#[rustfmt::skip]
static KOTLIN: Rules = Rules {
    blocks: &[
        comment("/*", "*/"),
        Block {
            hole: "${",
            flags: LINES | DOLLAR_NAMES,
            ..lines("\"\"\"", "\"\"\"")
        },
        Block {
            hole: "${",
            flags: DOLLAR_NAMES,
            ..string("\"", "\"")
        },
        string("'", "'"),
    ],
    keywords: &[
        "abstract", "actual", "annotation", "as", "break", "by", "catch", "class", "companion", "const",
        "constructor", "continue", "crossinline", "data", "do", "else", "enum", "expect", "external",
        "final", "finally", "for", "fun", "get", "if", "import", "in", "infix", "init", "inline", "inner",
        "interface", "internal", "is", "lateinit", "noinline", "object", "open", "operator", "out",
        "override", "package", "private", "protected", "public", "reified", "return", "sealed", "set",
        "suspend", "tailrec", "throw", "try", "typealias", "val", "value", "var", "vararg", "when", "where",
        "while",
    ],
    specials: &["it", "super", "this"],
    flags: NESTED | ANNOTATIONS | TYPE_CALLS,
    ..NOTHING
};

#[rustfmt::skip]
static SWIFT: Rules = Rules {
    blocks: &[
        comment("/*", "*/"),
        Block {
            escape: b'\\',
            hole: "\\(",
            ..lines("\"\"\"", "\"\"\"")
        },
        Block {
            hole: "\\(",
            ..string("\"", "\"")
        },
    ],
    keywords: &[
        "actor", "as", "associatedtype", "async", "await", "break", "case", "catch", "class", "continue",
        "convenience", "default", "defer", "deinit", "do", "dynamic", "else", "enum", "extension",
        "fallthrough", "fileprivate", "final", "for", "func", "get", "guard", "if", "import", "in",
        "indirect", "infix", "init", "inout", "internal", "is", "lazy", "let", "mutating", "nonisolated",
        "nonmutating", "open", "operator", "override", "private", "protocol", "public", "repeat",
        "required", "rethrows", "return", "set", "some", "static", "struct", "subscript", "switch", "throw",
        "throws", "try", "typealias", "unowned", "var", "weak", "where", "while",
    ],
    constants: &["false", "nil", "true"],
    specials: &["Self", "self", "super"],
    flags: NESTED | ANNOTATIONS | TYPE_CALLS,
    ..NOTHING
};

#[rustfmt::skip]
static DART: Rules = Rules {
    blocks: &[
        comment("/*", "*/"),
        lines("r'''", "'''"),
        lines("r\"\"\"", "\"\"\""),
        Block {
            escape: 0,
            ..string("r'", "'")
        },
        Block {
            escape: 0,
            ..string("r\"", "\"")
        },
        Block {
            escape: b'\\',
            hole: "${",
            flags: LINES | DOLLAR_NAMES,
            ..lines("'''", "'''")
        },
        Block {
            escape: b'\\',
            hole: "${",
            flags: LINES | DOLLAR_NAMES,
            ..lines("\"\"\"", "\"\"\"")
        },
        Block {
            hole: "${",
            flags: DOLLAR_NAMES,
            ..string("'", "'")
        },
        Block {
            hole: "${",
            flags: DOLLAR_NAMES,
            ..string("\"", "\"")
        },
    ],
    keywords: &[
        "abstract", "as", "assert", "async", "await", "base", "break", "case", "catch", "class", "const",
        "continue", "covariant", "default", "deferred", "do", "else", "enum", "export", "extends",
        "extension", "external", "factory", "final", "finally", "for", "get", "hide", "if", "implements",
        "import", "in", "interface", "is", "late", "library", "mixin", "new", "of", "on", "operator",
        "part", "required", "rethrow", "return", "sealed", "set", "show", "static", "switch", "sync",
        "throw", "try", "typedef", "when", "while", "with", "yield",
    ],
    types: &["bool", "double", "dynamic", "int", "num", "var", "void"],
    flags: NESTED | ANNOTATIONS | TYPE_CALLS,
    ..NOTHING
};

#[rustfmt::skip]
static RUBY: Rules = Rules {
    line_comments: &["#"],
    blocks: &[
        comment("=begin", "=end"),
        Block {
            hole: "#{",
            ..string("\"", "\"")
        },
        string("'", "'"),
        Block {
            hole: "#{",
            ..string("`", "`")
        },
    ],
    keywords: &[
        "BEGIN", "END", "alias", "and", "attr_accessor", "attr_reader", "attr_writer", "begin", "break",
        "case", "class", "def", "defined?", "do", "else", "elsif", "end", "ensure", "extend", "for", "if",
        "in", "include", "module", "next", "not", "or", "private", "protected", "public", "raise", "redo",
        "require", "require_relative", "rescue", "retry", "return", "then", "undef", "unless", "until",
        "when", "while", "yield",
    ],
    constants: &["false", "nil", "true"],
    specials: &["self", "super"],
    flags: SYMBOLS | DOLLARS | HASHES,
    ..NOTHING
};

#[rustfmt::skip]
static LUA: Rules = Rules {
    line_comments: &["--"],
    blocks: &[
        comment("--[[", "]]"),
        comment("--[=[", "]=]"),
        lines("[[", "]]"),
        lines("[=[", "]=]"),
        string("\"", "\""),
        string("'", "'"),
    ],
    keywords: &[
        "and", "break", "do", "else", "elseif", "end", "for", "function", "goto", "if", "in", "local", "not",
        "or", "repeat", "return", "then", "until", "while",
    ],
    constants: &["false", "nil", "true"],
    specials: &["self"],
    ..NOTHING
};

#[rustfmt::skip]
static POWERSHELL: Rules = Rules {
    line_comments: &["#"],
    blocks: &[
        comment("<#", "#>"),
        lines("@'", "'@"),
        Block {
            escape: b'`',
            hole: "$(",
            flags: LINES | DOLLAR_NAMES,
            ..lines("@\"", "\"@")
        },
        Block {
            escape: b'`',
            hole: "$(",
            flags: LINES | DOUBLED | DOLLAR_NAMES,
            ..lines("\"", "\"")
        },
        Block {
            flags: LINES | DOUBLED,
            ..lines("'", "'")
        },
    ],
    keywords: &[
        "begin", "break", "catch", "class", "continue", "data", "do", "dynamicparam", "else", "elseif", "end",
        "enum", "exit", "filter", "finally", "for", "foreach", "function", "hidden", "if", "in", "param",
        "process", "return", "static", "switch", "throw", "trap", "try", "until", "using", "while",
    ],
    constants: &["$false", "$null", "$true"],
    specials: &["$_", "$args", "$input", "$psitem", "$this"],
    flags: ANY_CASE | DOLLARS | DASHES,
    ..NOTHING
};

#[rustfmt::skip]
static BATCH: Rules = Rules {
    line_comments: &["::", "rem ", "REM ", "Rem ", "@rem ", "@REM "],
    blocks: &[Block {
        escape: 0,
        ..string("\"", "\"")
    }],
    keywords: &[
        "call", "cd", "cls", "copy", "del", "dir", "do", "echo", "else", "endlocal", "errorlevel", "exist",
        "exit", "for", "goto", "if", "in", "md", "mkdir", "move", "not", "pause", "popd", "pushd", "rd",
        "ren", "rmdir", "set", "setlocal", "shift", "start", "title", "type", "xcopy",
    ],
    constants: &["equ", "geq", "gtr", "leq", "lss", "neq", "nul", "off", "on"],
    specials: &[],
    flags: ANY_CASE | PERCENTS,
    ..NOTHING
};

#[rustfmt::skip]
static DOCKERFILE: Rules = Rules {
    line_comments: &["#"],
    blocks: &[
        Block {
            flags: DOLLAR_NAMES,
            ..string("\"", "\"")
        },
        string("'", "'"),
    ],
    keywords: &[
        "add", "arg", "as", "cmd", "copy", "entrypoint", "env", "expose", "from", "healthcheck", "label",
        "maintainer", "onbuild", "run", "shell", "stopsignal", "user", "volume", "workdir",
    ],
    constants: &[],
    specials: &[],
    flags: ANY_CASE | COMMANDS | DOLLARS | DASHES,
    ..NOTHING
};

#[rustfmt::skip]
static TERRAFORM: Rules = Rules {
    line_comments: &["#", "//"],
    blocks: &[
        comment("/*", "*/"),
        Block {
            hole: "${",
            ..string("\"", "\"")
        },
    ],
    keywords: &[
        "check", "data", "dynamic", "else", "endfor", "endif", "for", "for_each", "if", "import", "in",
        "locals", "module", "moved", "output", "provider", "removed", "resource", "terraform", "variable",
    ],
    types: &["any", "bool", "list", "map", "number", "object", "set", "string", "tuple"],
    specials: &["each", "local", "self", "var"],
    flags: SETTINGS | HASHES,
    ..NOTHING
};

fn rules(lang: Lang) -> &'static Rules {
    match lang {
        Lang::C => &C,
        Lang::CSharp => &CSHARP,
        Lang::Java => &JAVA,
        Lang::Kotlin => &KOTLIN,
        Lang::Swift => &SWIFT,
        Lang::Dart => &DART,
        Lang::Ruby => &RUBY,
        Lang::Lua => &LUA,
        Lang::PowerShell => &POWERSHELL,
        Lang::Batch => &BATCH,
        Lang::Dockerfile => &DOCKERFILE,
        Lang::Terraform => &TERRAFORM,
        _ => &CPP,
    }
}

pub fn line_comment(lang: Lang) -> Option<&'static str> {
    rules(lang).line_comments.first().copied()
}

pub fn block_comment(lang: Lang) -> Option<(&'static str, &'static str)> {
    let block = rules(lang)
        .blocks
        .iter()
        .find(|block| block.kind == Kind::Comment)?;
    Some((block.open, block.close))
}

/// Code between the marks of a string; the matching bracket ends the frame.
const HOLE: u8 = 1;
/// After `def self`: the name of a function follows the dot.
const DEFINES: u8 = 2;

pub fn code(lx: &mut Lexer) {
    let lang = lx.top.lang;
    let rules = rules(lang);

    if lx.pos == 0 {
        lx.top.prev = Prev::Start;
    }

    while lx.pos < lx.src.len() && lx.top.mode == Mode::Common {
        let byte = lx.at(lx.pos);

        if is_space(byte) {
            lx.spaces();
            continue;
        }

        let rest = lx.rest();

        // The mark of a comment may be the start of a longer one: `--` and `--[[`.
        if let Some(index) = rules
            .blocks
            .iter()
            .position(|b| rest.starts_with(b.open.as_bytes()) && b.counts_at(lx.pos))
        {
            let block = &rules.blocks[index];
            lx.top.prev = Prev::Value;

            if block.open == "/*" && rules.flags & NESTED != 0 {
                let doc = lx.at(lx.pos + 2) == b'*' && lx.at(lx.pos + 3) != b'/';
                lx.take(2, if doc { Kind::DocComment } else { Kind::Comment });
                lx.push(Frame::new(Mode::NestedComment, lang).flags(doc.into()));
            } else if block.open == "/*" {
                lx.open_comment(lang);
            } else {
                lx.take(block.open.len(), block.kind);
                lx.push(Frame::new(Mode::CommonBlock, lang).tag(index as u32));
            }

            return;
        }

        let commented = rules
            .line_comments
            .iter()
            .any(|mark| rest.starts_with(mark.as_bytes()));

        let hash_counts = rules.flags & HASHES != 0 || lx.pos == 0 || is_space(lx.at(lx.pos - 1));

        if commented && (byte != b'#' || hash_counts) {
            let doc = rest.starts_with(b"///") && lang != Lang::C;
            lx.to(lx.src.len(), if doc { Kind::DocComment } else { Kind::Comment });
        } else if starts_ident(byte) {
            word(lx, rules);
        } else if is_digit(byte) {
            lx.top.prev = Prev::Value;
            lx.number();

            // `1'000'000` in C++.
            while lx.at(lx.pos) == b'\'' && is_digit(lx.at(lx.pos + 1)) {
                lx.take(1, Kind::Number);
                lx.number();
            }
        } else {
            symbol(lx, rules, byte);
        }
    }
}

fn symbol(lx: &mut Lexer, rules: &Rules, byte: u8) {
    let next = lx.at(lx.pos + 1);
    let has = |flag: u16| rules.flags & flag != 0;
    let after_gap = lx.pos == 0 || !super::is_ident(lx.at(lx.pos - 1));

    match byte {
        b'#' if has(PREPROCESSOR) && lx.at_line_start() => {
            let name = lx.skip_spaces(lx.pos + 1);
            let end = lx.word_end(name);
            let include = &lx.src[name..end] == b"include";
            lx.to(end.max(lx.pos + 1), Kind::Keyword);
            lx.spaces();

            if include && lx.at(lx.pos) == b'<' {
                let rest = lx.rest();
                lx.take(memchr(b'>', rest).map_or(rest.len(), |at| at + 1), Kind::String);
            }
        }
        b'@' if has(ANNOTATIONS) && starts_ident(next) => {
            lx.to(lx.word_end(lx.pos + 1), Kind::Attribute);
        }
        b'@' if has(SYMBOLS) => {
            lx.top.prev = Prev::Value;
            let twice = usize::from(next == b'@');
            lx.to(lx.word_end(lx.pos + 1 + twice), Kind::Property);
        }
        b':' if has(SYMBOLS) && starts_ident(next) && after_gap && lx.top.prev != Prev::Path => {
            lx.top.prev = Prev::Value;
            lx.to(lx.word_end(lx.pos + 1), Kind::Constant);
        }
        b':' if has(PERCENTS) && lx.at_line_start() => lx.to(lx.src.len(), Kind::Function),
        b'%' | b'!' if has(PERCENTS) => percent(lx, byte),
        b'$' if has(DOLLARS) => dollar(lx, rules),
        b'-' if has(DASHES) && after_gap && (starts_ident(next) || next == b'-') => {
            let end = lx.dashed_end(lx.pos + 1);
            let mut buffer = [0; 20];
            let operator = matches!(
                lower(&lx.src[lx.pos + 1..end], &mut buffer),
                b"eq"
                    | b"ne"
                    | b"gt"
                    | b"ge"
                    | b"lt"
                    | b"le"
                    | b"like"
                    | b"notlike"
                    | b"match"
                    | b"notmatch"
                    | b"contains"
                    | b"notcontains"
                    | b"in"
                    | b"notin"
                    | b"replace"
                    | b"split"
                    | b"join"
                    | b"and"
                    | b"or"
                    | b"not"
                    | b"is"
                    | b"isnot"
                    | b"as"
                    | b"f"
            );
            lx.to(end, if operator { Kind::Operator } else { Kind::Attribute });
        }
        b'[' if has(ATTRIBUTES) && lx.at_line_start() => {
            lx.top.open();
            lx.top.prev = Prev::Attribute;
            lx.take(if next == b'[' { 2 } else { 1 }, Kind::Punctuation);
        }
        b'(' | b'{' | b'[' => {
            lx.top.open();
            // `[int]$count`, `[System.IO.Path]::Combine()`
            lx.top.prev = if byte == b'[' && has(DASHES) {
                Prev::Type
            } else {
                Prev::Start
            };
            lx.take(1, Kind::Punctuation);
        }
        b')' | b'}' | b']' => {
            let ends_hole = lx.top.flags & HOLE != 0 && lx.top.parens == 0;
            lx.top.close();
            lx.top.prev = match byte {
                b'}' => Prev::Start,
                b']' => Prev::Value,
                _ => Prev::Op,
            };
            lx.take(1, Kind::Punctuation);

            if ends_hole {
                lx.pop();
            }
        }
        b'.' if is_digit(next) && after_gap => lx.number(),
        b'.' => {
            lx.top.prev = if lx.top.flags & DEFINES != 0 {
                Prev::Func
            } else {
                Prev::Dot
            };
            lx.top.flags &= !DEFINES;
            lx.take(1, Kind::Punctuation);
        }
        b':' if next == b':' => {
            lx.top.prev = Prev::Path;
            lx.take(2, Kind::Punctuation);
        }
        b'-' | b'=' if next == b'>' => {
            let member = byte == b'-' && matches!(lx.top.lang, Lang::C | Lang::Cpp);
            lx.top.prev = if member { Prev::Dot } else { Prev::Op };
            lx.take(2, Kind::Operator);
        }
        // The end of a type, with a name after it: `int? Age`, `List<User> Users`.
        b'?' | b'>' if is_space(next) && lx.pos > 0 && !is_space(lx.at(lx.pos - 1)) => {
            lx.top.prev = Prev::Value;
            lx.take(1, Kind::Operator);
        }
        b';' | b',' => {
            lx.top.prev = Prev::Start;
            lx.take(1, Kind::Punctuation);
        }
        b'\\' => lx.escape(),
        _ if byte.is_ascii_punctuation() => {
            lx.top.prev = Prev::Op;
            lx.take(1, Kind::Operator);
        }
        _ => lx.char(Kind::Text),
    }
}

/// `$name`, `${name}` and `$env:NAME`
fn dollar(lx: &mut Lexer, rules: &Rules) {
    lx.top.prev = Prev::Value;
    let start = lx.pos;

    if lx.at(start + 1) == b'{' {
        let rest = lx.rest();
        lx.take(memchr(b'}', rest).map_or(rest.len(), |at| at + 1), Kind::Variable);
        return;
    }

    let mut end = lx.word_end(start + 1);

    if lx.at(end) == b':' && starts_ident(lx.at(end + 1)) {
        end = lx.word_end(end + 1);
    }

    let mut buffer = [0; 20];
    let name = lower(&lx.src[start..end], &mut buffer);

    let kind = if end == start + 1 {
        Kind::Operator
    } else if contains(rules.constants, name) {
        Kind::Constant
    } else if contains(rules.specials, name) {
        Kind::SpecialVariable
    } else {
        Kind::Variable
    };
    lx.to(end.max(start + 1), kind);
}

/// `%NAME%`, `!NAME!`, `%1`, `%~dp0` and `%%i`
fn percent(lx: &mut Lexer, mark: u8) {
    let start = lx.pos + 1;
    let name_end = lx.word_end(start);

    let end = match lx.at(start) {
        _ if name_end > start && lx.at(name_end) == mark => name_end + 1,
        b'%' | b'~' if mark == b'%' => lx.word_end(start + 1),
        b'0'..=b'9' | b'*' if mark == b'%' => start + 1,
        _ => {
            lx.take(1, Kind::Operator);
            return;
        }
    };
    lx.to(end, Kind::Property);
}

/// `FROM image AS name`, `ONBUILD RUN` and `HEALTHCHECK --interval=5m CMD`
fn is_command(lx: &Lexer, word: &[u8]) -> bool {
    let before = lx.src[..lx.pos].trim_ascii();
    let starts = |first: &[u8]| {
        before
            .get(..first.len())
            .is_some_and(|b| b.eq_ignore_ascii_case(first))
    };

    match word {
        b"as" => starts(b"from "),
        b"cmd" if starts(b"healthcheck") => true,
        _ => before.is_empty() || before.eq_ignore_ascii_case(b"onbuild"),
    }
}

fn contains(words: &[&str], word: &[u8]) -> bool {
    words.binary_search_by(|probe| probe.as_bytes().cmp(word)).is_ok()
}

fn word(lx: &mut Lexer, rules: &Rules) {
    let has = |flag: u16| rules.flags & flag != 0;
    let prev = lx.top.prev;
    let mut end = lx.word_end(lx.pos);

    if has(DASHES) {
        end = lx.dashed_end(lx.pos);
    } else if has(SYMBOLS) && matches!(lx.at(end), b'?' | b'!') && lx.at(end + 1) != b'=' {
        end += 1;
    }

    let word = &lx.src[lx.pos..end];
    let mut buffer = [0; 20];
    let known = if has(ANY_CASE) {
        lower(word, &mut buffer)
    } else {
        word
    };
    let next_at = lx.skip_spaces(end);
    let next = lx.at(next_at);
    let sets = next == b'=' && lx.at(next_at + 1) != b'=';
    lx.top.prev = Prev::Value;

    if matches!(prev, Prev::Dot | Prev::Path) {
        let kind = match next {
            b'(' => Kind::Function,
            _ if prev == Prev::Path && (is_capital(word) || next == b'<') => Kind::Type,
            _ => Kind::Property,
        };
        lx.to(end, kind);
        return;
    }

    if contains(rules.specials, known) {
        if prev == Prev::Func {
            lx.top.flags |= DEFINES;
        }

        lx.to(end, Kind::SpecialVariable);
        return;
    }

    // Kotlin and C# use some words only in some places: `value = 1`, `get()`.
    if contains(rules.keywords, known)
        && !(has(COMMANDS) && !is_command(lx, known))
        && prev != Prev::Func
        && !(sets && prev == Prev::Start && has(SETTINGS))
    {
        lx.top.prev = match known {
            b"class" | b"struct" | b"interface" | b"enum" | b"record" | b"namespace" | b"new"
            | b"extends" | b"implements" | b"module" | b"protocol" | b"extension" | b"trait"
            | b"typealias" => Prev::Type,
            b"fun" | b"func" | b"def" | b"function" => Prev::Func,
            _ => Prev::Op,
        };
        lx.to(end, Kind::Keyword);
        return;
    }

    let capital = is_capital(word);

    let kind = match next {
        _ if contains(rules.constants, known) => Kind::Constant,
        _ if contains(rules.types, known) => Kind::Type,
        _ if prev == Prev::Func => Kind::Function,
        _ if prev == Prev::Attribute => Kind::Attribute,
        _ if prev == Prev::Type => Kind::Type,
        b'(' if capital && has(TYPE_CALLS) => Kind::Type,
        b'(' => Kind::Function,
        b':' if has(SYMBOLS) && next_at == end && lx.at(end + 1) != b':' => Kind::Constant,
        _ if sets && has(SETTINGS) => Kind::Property,
        _ if is_screaming(word) => Kind::Constant,
        _ if has(DASHES) && word.contains(&b'-') => Kind::Function,
        // `string Name { get; }` and `new User { Name = "x" }`
        _ if capital && (prev == Prev::Value || sets && prev == Prev::Start) => Kind::Property,
        _ if capital && !has(DASHES) => Kind::Type,
        _ => Kind::Variable,
    };
    lx.to(end, kind);
}

/// The inside of a string or of a block comment.
pub fn block(lx: &mut Lexer) {
    let block = &rules(lx.top.lang).blocks[lx.top.tag as usize];
    let close = block.close.as_bytes();
    let mut end = lx.pos;

    while end < lx.src.len() {
        let byte = lx.at(end);

        if byte == close[0] && lx.starts_with(end, close) && block.counts_at(end) {
            if block.flags & DOUBLED != 0 && lx.starts_with(end + 1, close) {
                lx.to(end, block.kind);
                lx.take(2, Kind::Escape);
                end = lx.pos;
                continue;
            }

            lx.to(end + close.len(), block.kind);
            lx.pop();
            return;
        }

        if !block.hole.is_empty() && lx.starts_with(end, block.hole.as_bytes()) {
            lx.to(end, block.kind);

            // `{{` is a brace in a C# string.
            if block.hole == "{" && lx.at(end + 1) == b'{' {
                lx.take(2, Kind::Escape);
                end = lx.pos;
                continue;
            }

            lx.take(block.hole.len(), Kind::Punctuation);
            lx.push(Frame::new(Mode::Common, lx.top.lang).flags(HOLE));
            return;
        }

        if block.escape != 0 && byte == block.escape {
            lx.to(end, block.kind);
            lx.escape();
            end = lx.pos;
            continue;
        }

        if byte == b'$' && block.flags & DOLLAR_NAMES != 0 && starts_ident(lx.at(end + 1)) {
            lx.to(end, block.kind);
            lx.to(lx.word_end(end + 1), Kind::Variable);
            end = lx.pos;
            continue;
        }

        end += 1;
    }

    lx.to(end, block.kind);
}

/// A string that must end on its line does so, also when its quote is missing.
pub fn end_line(lx: &mut Lexer) {
    if lx.src.last() == Some(&b'\\') {
        return;
    }

    let open = |lx: &Lexer| {
        lx.frames().any(|frame| {
            frame.mode == Mode::CommonBlock && rules(frame.lang).blocks[frame.tag as usize].flags & LINES == 0
        })
    };

    while open(lx) {
        lx.pop();
    }
}

/// The output of `diff` and `git diff`, which has a meaning only for whole lines.
pub fn diff(lx: &mut Lexer) {
    let kind = match lx.at(lx.pos) {
        b'+' if lx.starts_with(lx.pos, b"+++ ") => Kind::Heading,
        b'-' if lx.starts_with(lx.pos, b"--- ") => Kind::Heading,
        b'+' | b'>' => Kind::String,
        b'-' | b'<' => Kind::Tag,
        b'@' => Kind::Function,
        b' ' => Kind::Text,
        _ => Kind::Comment,
    };
    lx.to(lx.src.len(), kind);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_are_sorted() {
        for lang in Lang::ALL {
            let rules = rules(lang);

            for words in [rules.keywords, rules.types, rules.constants, rules.specials] {
                assert!(words.is_sorted(), "{lang:?} {words:?}");
            }
        }
    }
}
