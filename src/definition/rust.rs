//! Rust.

use super::DefKind;
use super::parsed::{MAX_MODULE, Place, Reader};
use crate::syntax::Kind;
use std::ops::Range;

pub fn parse(reader: &mut Reader) {
    let mut stack = vec![(usize::MAX, reader.whole_file())];
    let mut index = 0;

    while index < reader.len() {
        while stack.len() > 1 && stack[stack.len() - 1].0 <= index {
            stack.pop();
        }

        let place = stack[stack.len() - 1].1.clone();

        if reader.are(index, b"=>") && place.local {
            match_arm(reader, index, &place);
        } else if reader.is(index, b'|') && place.local {
            closure(reader, index, &place);
        } else if reader.is(index, b'{') && place.local {
            let close = reader.close(index);

            if place.scope.end != reader.range(close).end {
                stack.push((close, place.function(reader.span(index, close))));
            }
        } else if reader.word(index) == "macro_rules" {
            reader.add(
                index + 2,
                DefKind::Function,
                &Place {
                    local: false,
                    ..place
                },
            );
        } else if reader.kind(index) == Some(Kind::Keyword) {
            keyword(reader, index, &place, &mut stack);
        }

        index += 1;
    }
}

fn keyword(reader: &mut Reader, index: usize, place: &Place, stack: &mut Vec<(usize, Place)>) {
    let name = index + 1;

    match reader.word(index) {
        "use" => {
            let limit = reader.len().min(name + 1000);
            let end = (name..limit).find(|at| reader.is(*at, b';')).unwrap_or(limit);
            use_tree(reader, name..end, "", place, 0);
        }
        "fn" if reader.is_name(name) => {
            if let Some(open) = function(reader, name, place) {
                stack.push(open);
            }
        }
        "struct" | "union" | "enum" | "trait" if reader.is_name(name) => {
            if let Some(open) = shape(reader, index, place) {
                stack.push(open);
            }
        }
        "type" if reader.is_name(name) => {
            if place.owner.is_some() {
                reader.add_member(name, DefKind::Type, place);
            } else {
                reader.add(name, DefKind::Type, place);
            }
        }
        "const" | "static" => {
            let name = name + usize::from(reader.word(name) == "mut");

            if reader.is_name(name) && reader.is(name + 1, b':') {
                let hint = reader.type_after(name);
                let decl = if place.owner.is_some() && !place.local {
                    reader.add_member(name, DefKind::Constant, place)
                } else {
                    reader.add(name, DefKind::Constant, place)
                };
                decl.type_name = hint;
            }
        }
        "mod" if reader.is_name(name) => {
            reader.add(name, DefKind::Type, place);

            if reader.is(name + 1, b'{') {
                let close = reader.close(name + 1);
                let scope = reader.span(name + 1, close);
                stack.push((
                    close,
                    Place {
                        scope,
                        ..place.clone()
                    },
                ));
            } else {
                // `mod name;` leads to a file.
                let module = format!("self::{}", reader.word(name));
                let last = reader.out.decls.len() - 1;
                reader.out.decls[last].import = Some(super::parsed::Import { module, name: None });
            }
        }
        "impl" => {
            if let Some(open) = implementation(reader, index, place) {
                stack.push(open);
            }
        }
        "let" => local(reader, index, place),
        "for" if place.local => {
            let end = (name..reader.len().min(name + 100)).find(|at| reader.is_keyword(*at, "in"));

            if let Some(end) = end {
                let place = block_place(reader, end, index, place);
                pattern(reader, name, end, &place);
            }
        }
        _ => {}
    }
}

/// `a::b::{c, d as e, self}`. Returns the index after the tree.
fn use_tree(reader: &mut Reader, tokens: Range<usize>, prefix: &str, place: &Place, depth: usize) -> usize {
    let mut index = tokens.start;
    let mut path = prefix.to_owned();

    while index < tokens.end && depth < 20 && path.len() <= MAX_MODULE {
        if reader.are(index, b"::") {
            index += 2;
        } else if reader.is(index, b'{') {
            let close = reader.close(index).min(tokens.end);
            index += 1;

            while index < close && reader.spend(1) {
                let next = use_tree(reader, index..close, &path, place, depth + 1);
                index = next.max(index + 1);
            }

            return close + 1;
        } else if reader.word(index) == "as" {
            reader.add_import(index + 1, &path, None, place);
            return index + 2;
        } else if reader.is(index, b'*') {
            // A glob brings unknown names; the empty name marks it.
            let module = path.clone();
            reader.add_import(index, &module, Some("*"), place);
            return index + 1;
        } else if reader.sign(index) == 0 {
            let word = reader.word(index);
            let this = word == "self" && !path.is_empty();

            if !this {
                if !path.is_empty() {
                    path.push_str("::");
                }

                path.push_str(word);
            }

            let last = !reader.are(index + 1, b"::") && reader.word(index + 1) != "as";

            if last {
                if this {
                    // `use a::b::{self}`: the token does not name it, so its own text would not match.
                    reader.add_import(index, &path, Some("self"), place);
                } else {
                    reader.add_import(index, &path, None, place);
                }

                return index + 1;
            }

            index += 1;
        } else {
            return index + 1;
        }
    }

    index
}

fn function(reader: &mut Reader, name: usize, place: &Place) -> Option<(usize, Place)> {
    if place.owner.is_some() && !place.local {
        reader.add_member(name, DefKind::Method, place);
    } else {
        reader.add(name, DefKind::Function, place);
    }

    let open = reader.skip_generics(name + 1);

    if !reader.is(open, b'(') {
        return None;
    }

    let close = reader.close(open);
    let mut body = close + 1;

    // A bracket that closes without one that opened it: this head stands inside another one. A
    // macro may list heads with commas between them; `fn(u8)` is a type and no head.
    while body < reader.len()
        && !matches!(reader.sign(body), b'{' | b';' | b'}' | b')' | b']')
        && !(reader.word(body) == "fn" && reader.is_name(body + 1))
    {
        body = reader.step(body);
    }

    if !reader.is(body, b'{') {
        return None;
    }

    let end = reader.close(body);
    let inner = place.function(reader.span(name, end));
    reader.add_type_parameters(name + 1, &inner);

    for index in open + 1..close {
        if !reader.spend(1) {
            break;
        }

        let named = reader.is_name(index) && reader.is(index + 1, b':') && !reader.is(index + 2, b':');

        if named && !reader.is(index - 1, b':') {
            let hint = reader.type_after(index);
            reader.add(index, DefKind::Variable, &inner).type_name = hint;
        } else if reader.kind(index) == Some(Kind::Variable) && in_pattern(reader, index) {
            reader.add(index, DefKind::Variable, &inner);
        }
    }

    Some((end, inner))
}

/// `(a, b): (u8, u8)` in parameters.
fn in_pattern(reader: &Reader, index: usize) -> bool {
    matches!(reader.sign(index + 1), b',' | b')') && matches!(reader.sign(index - 1), b',' | b'(')
}

/// A type with its fields, variants or methods.
fn shape(reader: &mut Reader, keyword: usize, place: &Place) -> Option<(usize, Place)> {
    let name = keyword + 1;
    reader.add(name, DefKind::Type, place);
    let mut open = name + 1;

    while open < reader.len() && open < name + 300 && !matches!(reader.sign(open), b'{' | b';' | b'}') {
        // The body of `struct A(B);` has no names.
        open = reader.step(open);
    }

    if !reader.is(open, b'{') {
        return None;
    }

    let close = reader.close(open);
    let owner = reader.range(name);
    let body = reader.span(open, close);
    reader.out.bodies.push((owner.clone(), body));
    let scope = place.function(reader.span(name, close));
    reader.add_type_parameters(name + 1, &scope);
    let inner = Place {
        owner: Some(owner),
        ..place.clone()
    };

    match reader.word(keyword) {
        // The methods of a trait are functions with a body, or without.
        "trait" => return Some((close, inner)),
        "enum" => {
            let mut index = open + 1;

            while index < close {
                // `#[default]` is one attribute token, and more of them when it has strings in it.
                let attribute = |at| reader.kind(at) == Some(Kind::Attribute);
                let starts = matches!(reader.sign(index - 1), b'{' | b',' | b']') || attribute(index - 1);

                if starts && reader.is_name(index) && !attribute(index) {
                    reader.add_member(index, DefKind::Constant, &inner);
                }

                index = reader.step(index);
            }
        }
        _ => {
            let mut index = open + 1;

            while index < close {
                if reader.is(index + 1, b':') && !reader.is(index + 2, b':') && reader.is_name(index) {
                    let hint = reader.type_after(index);
                    reader.add_member(index, DefKind::Variable, &inner).type_name = hint;
                }

                index = reader.step(index);
            }
        }
    }

    None
}

/// `impl<T> Trait for Type<T> { ... }`: the functions in it belong to the type.
fn implementation(reader: &mut Reader, keyword: usize, place: &Place) -> Option<(usize, Place)> {
    let mut index = reader.skip_generics(keyword + 1);
    let mut owner = None;

    // `-> impl Iterator` has no body of its own.
    if keyword > 0
        && matches!(
            reader.sign(keyword - 1),
            b'>' | b':' | b'(' | b',' | b'<' | b'&' | b'='
        )
    {
        return None;
    }

    while index < reader.len() && index < keyword + 300 {
        match reader.sign(index) {
            b'{' => break,
            b';' | b'}' => return None,
            b'<' => index = reader.skip_generics(index).max(index + 1) - 1,
            b'(' | b'[' => index = reader.close(index),
            _ if reader.word(index) == "where" => {
                while index < reader.len() && !matches!(reader.sign(index), b'{' | b';' | b'}') {
                    index = reader.step(index);
                }

                break;
            }
            _ if reader.kind(index) == Some(Kind::Type) => owner = Some(index),
            _ => {}
        }

        index += 1;
    }

    if !reader.is(index, b'{') {
        return None;
    }

    let close = reader.close(index);
    let owner = owner.map(|at| reader.range(at));

    let scope = place.function(reader.span(keyword, close));
    reader.add_type_parameters(keyword + 1, &scope);

    if let Some(owner) = owner.clone() {
        let body = reader.span(index, close);
        reader.out.bodies.push((owner, body));
    }

    Some((
        close,
        Place {
            owner,
            ..place.clone()
        },
    ))
}

/// `let a = ...`, `if let Some(b) = ...`
fn local(reader: &mut Reader, keyword: usize, place: &Place) {
    let start = keyword + 1;
    let mut end = start;

    while end < reader.len() && end < start + 200 && !matches!(reader.sign(end), b'=' | b';' | b'{' | b'}') {
        let colon = reader.is(end, b':') && !reader.is(end + 1, b':') && !reader.is(end - 1, b':');

        if colon {
            break;
        }

        end = reader.step(end);
    }

    // `let Point { x, y } = point`
    if reader.is(end, b'{') {
        end = reader.close(end) + 1;
    }

    let conditional = keyword > 0 && matches!(reader.word(keyword - 1), "if" | "while" | "&");

    if conditional {
        let place = block_place(reader, end, keyword, place);
        pattern(reader, start, end, &place);
    } else {
        // The value still sees an older variable with the same name.
        let after = reader.range(reader.expression_end(end)).start;
        let scope = after.min(place.scope.end)..place.scope.end;
        pattern(
            reader,
            start,
            end,
            &Place {
                scope,
                ..place.clone()
            },
        );
    }
}

/// The names in the head of a block live until the block ends.
fn block_place(reader: &Reader, from: usize, start: usize, place: &Place) -> Place {
    let mut brace = from;

    while brace < reader.len() && brace < from + 300 && !matches!(reader.sign(brace), b'{' | b';' | b'}') {
        brace = reader.step(brace);
    }

    if reader.is(brace, b'{') {
        return place.function(reader.span(start, reader.close(brace)));
    }

    place.clone()
}

/// Adds the names that a pattern binds: lower case, no path, no call, no field.
fn pattern(reader: &mut Reader, start: usize, end: usize, place: &Place) {
    for index in start..end.min(start + 300) {
        if !reader.spend(1) {
            break;
        }

        let path = reader.are(index + 1, b"::") || index > 1 && reader.are(index - 2, b"::");
        let field = reader.is(index + 1, b':');
        let lower = matches!(reader.kind(index), Some(Kind::Variable | Kind::Property));

        if lower && !path && !(field && index + 1 < end) && reader.word(index) != "_" {
            let hint = reader.type_after(index);
            reader.add(index, DefKind::Variable, place).type_name = hint;
        }
    }
}

/// `Some(x) if x > 1 => ...`: the pattern starts after the arm before.
fn match_arm(reader: &mut Reader, arrow: usize, place: &Place) {
    let mut start = arrow;

    while start > 0 && arrow - start < 100 && reader.spend(1) {
        let before = start - 1;
        let opens = matches!(reader.sign(before), b'{' | b',' | b'}');

        // The bracket of a pattern closes before the arrow, the one of the `match` does not.
        if opens && !(before..arrow).any(|at| reader.is(at, b')') && opens_before(reader, before, at)) {
            break;
        }

        start = before;
    }

    let guard = (start..arrow)
        .find(|at| reader.is_keyword(*at, "if"))
        .unwrap_or(arrow);
    let end = if reader.is(arrow + 2, b'{') {
        reader.close(arrow + 2)
    } else {
        reader.expression_end(arrow + 2)
    };
    let place = place.function(reader.span(start, end));
    pattern(reader, start, guard, &place);
}

/// Whether the bracket that closes at `close` was opened before `index`.
fn opens_before(reader: &Reader, index: usize, close: usize) -> bool {
    !(index..close).any(|at| reader.close(at) == close)
}

/// `|a, (b, c)| ...`
fn closure(reader: &mut Reader, bar: usize, place: &Place) {
    // `a | b` has a value on its left side.
    let starts = bar > 0
        && (matches!(
            reader.sign(bar - 1),
            b'(' | b',' | b'=' | b'{' | b';' | b'&' | b'>'
        ) || matches!(reader.word(bar - 1), "move" | "return"));

    if !starts {
        return;
    }

    let Some(end) = (bar + 1..reader.len().min(bar + 100)).find(|at| reader.is(*at, b'|')) else {
        return;
    };
    let body = end + 1;
    let last = if reader.is(body, b'{') {
        reader.close(body)
    } else {
        reader.expression_end(body)
    };
    let place = place.function(reader.span(bar, last));
    let mut index = bar + 1;

    while index < end {
        let stop = (index..end)
            .find(|at| reader.is(*at, b':') && !reader.is(at + 1, b':'))
            .unwrap_or(end);
        pattern(reader, index, stop + 1, &place);
        // The type goes on until the comma.
        index = (stop..end).find(|at| reader.is(*at, b',')).unwrap_or(end) + 1;
    }
}
