//! Go.

use super::DefKind;
use super::parsed::{Place, Reader};
use crate::syntax::Kind;

pub fn parse(reader: &mut Reader) {
    let mut stack = vec![(usize::MAX, reader.whole_file())];

    for index in 0..reader.len() {
        while stack.len() > 1 && stack[stack.len() - 1].0 <= index {
            stack.pop();
        }

        let place = stack[stack.len() - 1].1.clone();

        if reader.is(index, b'{') && place.local {
            let close = reader.close(index);

            // A function has its place already, with its parameters in it.
            if place.scope.end != reader.range(close).end {
                stack.push((close, place.function(reader.span(index, close))));
            }

            continue;
        }

        if reader.are(index, b":=") {
            short_variables(reader, index, &place);
            continue;
        }

        if reader.kind(index) != Some(Kind::Keyword) {
            continue;
        }

        match reader.word(index) {
            "import" => imports(reader, index),
            "func" => {
                if let Some(open) = function(reader, index, &place) {
                    stack.push(open);
                }
            }
            "type" => group(reader, index, |reader, name| type_name(reader, name, &place)),
            "const" => group(reader, index, |reader, name| {
                names(reader, name, DefKind::Constant, &place);
            }),
            "var" => group(reader, index, |reader, name| {
                names(reader, name, DefKind::Variable, &place);
            }),
            _ => {}
        }
    }
}

/// Calls `read` with the first token after the keyword, or of each line in its parentheses.
fn group(reader: &mut Reader, keyword: usize, mut read: impl FnMut(&mut Reader, usize)) {
    let open = keyword + 1;

    if !reader.is(open, b'(') {
        read(reader, open);
        return;
    }

    let close = reader.close(open);
    let mut index = open + 1;

    while index < close {
        if reader.line(index) > reader.line(index - 1) || index == open + 1 || reader.is(index - 1, b';') {
            read(reader, index);
        }

        index = if matches!(reader.sign(index), b'(' | b'[' | b'{') {
            reader.close(index)
        } else {
            index
        } + 1;
    }
}

fn imports(reader: &mut Reader, keyword: usize) {
    let place = reader.whole_file();

    group(reader, keyword, |reader, index| {
        let named = reader.string(index).is_none();
        let path = index + usize::from(named);

        if let Some(module) = reader.string(path).map(str::to_owned) {
            // Without a name of its own the last part of the path stands for the package.
            reader.add_import(index, &module, None, &place);
        }
    });
}

fn names(reader: &mut Reader, start: usize, kind: DefKind, place: &Place) {
    let mut index = start;

    while reader.is_name(index) {
        let hint = reader.type_after(index).or_else(|| type_next(reader, index + 1));
        reader.add(index, kind, place).type_name = hint;

        if !reader.is(index + 1, b',') {
            return;
        }

        index += 2;
    }
}

/// `Server`, `*Server` or `*http.Server`
fn type_next(reader: &Reader, start: usize) -> Option<std::ops::Range<usize>> {
    let mut index = start;

    // The type of `a` in `a, b Server`.
    while reader.is(index, b',') && reader.is_name(index + 1) && index < start + 20 {
        index += 2;
    }

    index += usize::from(reader.is(index, b'*'));

    if reader.is(index + 1, b'.') {
        index += 2;
    }

    (reader.kind(index) == Some(Kind::Type)).then(|| reader.range(index))
}

fn type_name(reader: &mut Reader, name: usize, place: &Place) {
    if !reader.is_name(name) {
        return;
    }

    reader.add(name, DefKind::Type, place);
    let shape = name + 1;
    let start = if reader.is(shape, b'[') {
        reader.close(shape) + 1
    } else {
        shape
    };

    if !matches!(reader.word(start), "struct" | "interface") || !reader.is(start + 1, b'{') {
        return;
    }

    let open = start + 1;
    let close = reader.close(open);
    let owner = Some(reader.range(name));
    let body = reader.span(open, close);
    reader.out.bodies.push((reader.range(name), body));
    let place = Place {
        owner,
        ..place.clone()
    };
    let mut index = open + 1;

    while index < close {
        // `a, b int; c string`
        let first = reader.line(index) > reader.line(index - 1)
            || index == open + 1
            || matches!(reader.sign(index - 1), b';' | b',');

        // `sync.Mutex` on its own is a field with the name `Mutex`.
        if first && reader.is(index + 1, b'.') {
            index += 2;
        }

        if first && reader.is_name(index) {
            let kind = if reader.is(index + 1, b'(') {
                DefKind::Method
            } else {
                DefKind::Variable
            };
            let hint = type_next(reader, index + 1);
            reader.add_member(index, kind, &place).type_name = hint;
        }

        index = if matches!(reader.sign(index), b'(' | b'[' | b'{') {
            reader.close(index)
        } else {
            index
        } + 1;
    }
}

fn function(reader: &mut Reader, keyword: usize, place: &Place) -> Option<(usize, Place)> {
    let mut index = keyword + 1;
    let mut receiver = None;

    // `func (s *Server) Run()`
    if reader.is(index, b'(') && reader.is_name(reader.close(index) + 1) && !place.local {
        receiver = Some(index);
        index = reader.close(index) + 1;
    }

    if reader.is_name(index) {
        if let Some(open) = receiver {
            let owner = (open + 1..index).find(|at| reader.kind(*at) == Some(Kind::Type));
            let place = Place {
                owner: owner.map(|at| reader.range(at)),
                ..place.clone()
            };
            reader.add_member(index, DefKind::Method, &place);
        } else {
            reader.add(index, DefKind::Function, place);
        }

        index += 1;
    }

    let generics = index;

    if reader.is(index, b'[') {
        index = reader.close(index) + 1;
    }

    if !reader.is(index, b'(') {
        return None;
    }

    let close = reader.close(index);
    let results = close + 1;
    let mut body = if reader.is(results, b'(') {
        reader.close(results) + 1
    } else {
        results
    };

    while body < reader.len() && body < results + 40 && !reader.is(body, b'{') {
        // Only a type stands between the parameters and the body.
        if matches!(reader.sign(body), b')' | b',' | b';' | b'}') || reader.line(body) > reader.line(body - 1)
        {
            return None;
        }

        // `func() interface{} {`
        body += if matches!(reader.word(body), "interface" | "struct") {
            3
        } else {
            1
        };
    }

    if !reader.is(body, b'{') {
        return None;
    }

    let end = reader.close(body);
    let inner = place.function(reader.span(keyword, end));
    reader.add_type_parameters(generics, &inner);

    for open in [receiver, Some(index), reader.is(results, b'(').then_some(results)]
        .into_iter()
        .flatten()
    {
        parameters(reader, open, &inner);
    }

    Some((end, inner))
}

/// `(a, b int, c *Server)`: a name is followed by its type or by a comma.
fn parameters(reader: &mut Reader, open: usize, place: &Place) {
    let close = reader.close(open);
    let mut index = open + 1;

    while index < close {
        let start = index == open + 1 || reader.is(index - 1, b',');

        if start && reader.kind(index) == Some(Kind::Variable) && !reader.is(index + 1, b'.') {
            let hint = type_next(reader, index + 1);
            reader.add(index, DefKind::Variable, place).type_name = hint;
        }

        index = if matches!(reader.sign(index), b'(' | b'[' | b'{') {
            reader.close(index)
        } else {
            index
        } + 1;
    }
}

/// Go has no semicolons: a statement ends with the line, unless a bracket or a sign goes on.
fn statement_end(reader: &Reader, start: usize) -> usize {
    let mut index = start;

    while index < reader.len().min(start + 2000) {
        let last = matches!(reader.sign(index), 0 | b')' | b']' | b'}');
        index = if matches!(reader.sign(index), b'(' | b'[' | b'{') {
            reader.close(index)
        } else {
            index
        } + 1;

        if last || reader.is(index - 1, b')') || reader.is(index - 1, b'}') {
            let ended =
                reader.line(index) > reader.line(index - 1) || matches!(reader.sign(index), b';' | b'}');

            if ended && !reader.is(index, b'.') {
                return index;
            }
        }
    }

    index
}

/// `a, b := ...`. In the head of an `if` or `for` the names live in the block after it.
fn short_variables(reader: &mut Reader, sign: usize, place: &Place) {
    let mut names = Vec::new();
    let mut index = sign;

    while index > 0 && reader.is_name(index - 1) {
        names.push(index - 1);
        index = index.saturating_sub(2);

        if !reader.is(index, b',') {
            break;
        }
    }

    let mut place = place.clone();
    // The value still sees an older variable with the same name.
    let after = reader.range(statement_end(reader, sign + 2)).start;
    place.scope.start = after.min(place.scope.end);

    if matches!(reader.word(index), "if" | "for" | "switch")
        && names.last().is_none_or(|name| *name == index + 1)
    {
        let brace = (sign..reader.len().min(sign + 200)).find(|at| {
            reader.is(*at, b'{') && reader.sign(at + 1) != b'}' && reader.line(at + 1) > reader.line(*at)
        });

        if let Some(brace) = brace {
            place.scope = reader.span(index, reader.close(brace));
        }
    }

    for name in names {
        let hint = reader
            .type_after(sign + 1)
            .or_else(|| type_next(reader, sign + 2 + usize::from(reader.is(sign + 2, b'&'))));
        reader.add(name, DefKind::Variable, &place).type_name = hint;
    }
}
