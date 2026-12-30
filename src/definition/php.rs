//! PHP.

use super::DefKind;
use super::parsed::{Place, Reader};
use crate::syntax::Kind;

/// Longer lists of parameters or constants are broken code.
const MAX_TOKENS: usize = 2000;

struct Open {
    close: usize,
    /// The body of a class, an interface, a trait or an enum.
    class: bool,
    place: Place,
}

pub fn parse(reader: &mut Reader) {
    let mut stack = vec![Open {
        close: usize::MAX,
        class: false,
        place: reader.whole_file(),
    }];
    let mut index = 0;

    while index < reader.len() {
        while stack.len() > 1 && stack[stack.len() - 1].close <= index {
            stack.pop();
        }

        let top = &stack[stack.len() - 1];
        let place = top.place.clone();
        let class = top.class;

        if reader.kind(index) != Some(Kind::Keyword) {
            if !class {
                variable(reader, index, &place);
            }

            index += 1;
            continue;
        }

        match reader.word(index) {
            "namespace" if reader.is_name(index + 1) => {
                let (name, _) = qualified(reader, index + 1);
                reader.out.namespace = name;
            }
            "use" if !class && !reader.is(index + 1, b'(') => {
                // The `function` in `use function a\b` defines nothing.
                index = imports(reader, index);
                continue;
            }
            "function" | "fn" => {
                if let Some(open) = function(reader, index, &place, class) {
                    stack.push(open);
                }
            }
            "class" | "interface" | "trait" | "enum" => {
                if let Some(open) = class_like(reader, index, &place) {
                    // Everything up to the brace is only the head.
                    index = open.0;
                    stack.push(open.1);
                }
            }
            "const" => {
                constants(reader, index, &place, class);
            }
            "case" if class && reader.is_name(index + 1) => {
                reader.add_member(index + 1, DefKind::Constant, &place);
            }
            "public" | "private" | "protected" | "var" | "readonly" => property(reader, index, &place),
            _ => {}
        }

        index += 1;
    }
}

/// `App\Models\User`, and the index after it.
pub fn qualified(reader: &Reader, start: usize) -> (String, usize) {
    let mut index = start;

    while reader.is(index, b'\\') || reader.is_name(index) && (index == start || reader.is(index - 1, b'\\'))
    {
        index += 1;
    }

    let name = if index > start {
        &reader.text[reader.span(start, index - 1)]
    } else {
        ""
    };
    (name.trim_matches('\\').to_owned(), index)
}

/// `use A\B;`, `use A\B as C;`, `use A\{B, C as D};` and `use function A\b;`
/// Returns the index after the names.
fn imports(reader: &mut Reader, keyword: usize) -> usize {
    let place = reader.whole_file();
    let kind = matches!(reader.word(keyword + 1), "function" | "const");
    let mut index = keyword + 1 + usize::from(kind);

    loop {
        let (name, after) = qualified(reader, index);

        if after == index {
            return index;
        }

        if reader.is(after, b'{') {
            let close = reader.close(after).min(after + 500);
            index = after + 1;

            while index < close {
                let (last, after) = qualified(reader, index);
                index = import(reader, after, &format!("{name}\\{last}"), &place) + 1;
            }

            return index;
        }

        index = import(reader, after, &name, &place);

        if !reader.is(index, b',') {
            return index;
        }

        index += 1;
    }
}

/// Adds the import whose name ends before `after`; returns the index after its alias.
fn import(reader: &mut Reader, after: usize, module: &str, place: &Place) -> usize {
    let renamed = reader.word(after) == "as";
    let local = if renamed { after + 1 } else { after - 1 };

    if reader.is_name(local) {
        reader.add_import(local, module, None, place);
    }

    if renamed { after + 2 } else { after }
}

fn function(reader: &mut Reader, keyword: usize, place: &Place, class: bool) -> Option<Open> {
    let mut index = keyword + 1 + usize::from(reader.is(keyword + 1, b'&'));

    if reader.kind(index) == Some(Kind::Function) {
        if class {
            reader.add_member(index, DefKind::Method, place);
        } else {
            reader.add(
                index,
                DefKind::Function,
                &Place {
                    local: false,
                    ..place.clone()
                },
            );
        }

        index += 1;
    }

    if !reader.is(index, b'(') {
        return None;
    }

    let close = reader.close(index);
    let mut body = close + 1;

    // `use ($a, &$b)` and the return type.
    while body < reader.len() && body < close + 60 {
        match reader.sign(body) {
            b'{' | b';' | b'=' | b'}' => break,
            b'(' => body = reader.close(body),
            _ => {}
        }

        body += 1;
    }

    let arrow = reader.are(body, b"=>");
    let end = match reader.sign(body) {
        b'{' => reader.close(body),
        b'=' if arrow => reader.expression_end(body + 2),
        _ => close,
    };
    let inner = place.function(reader.span(index, end));

    for at in index + 1..close.min(index + MAX_TOKENS) {
        if !reader.spend(1) {
            break;
        }

        // Default values may hold closures, but no parameter follows a bracket directly.
        if reader.word(at).starts_with('$') && !reader.is(at + 1, b'-') {
            let hint = type_before(reader, at);
            let promoted = (at.saturating_sub(5).max(index + 1)..at)
                .rev()
                .take_while(|before| !reader.is(*before, b','))
                .any(|before| {
                    matches!(
                        reader.word(before),
                        "public" | "private" | "protected" | "readonly"
                    )
                });

            if promoted {
                reader.add_member(at, DefKind::Variable, place).type_name = hint.clone();
            }

            reader.add_first_value(at, DefKind::Variable, &inner);

            if let Some(decl) = reader.out.decls.last_mut()
                && hint.is_some()
            {
                decl.type_name = hint;
            }
        }
    }

    // An arrow function sees the variables around it, so its values belong there.
    if arrow {
        return None;
    }

    reader.is(body, b'{').then_some(Open {
        close: end,
        class: false,
        place: inner,
    })
}

/// `User $user`, `?User $user`
fn type_before(reader: &Reader, index: usize) -> Option<std::ops::Range<usize>> {
    let before = index.checked_sub(1)?;
    (reader.kind(before) == Some(Kind::Type)).then(|| reader.range(before))
}

fn class_like(reader: &mut Reader, keyword: usize, place: &Place) -> Option<(usize, Open)> {
    let name = keyword + 1;
    let named = reader.kind(name) == Some(Kind::Type) && !reader.is_keyword(name, "extends");
    // `Foo::class` is no class.
    let before = keyword.checked_sub(1).map_or(0, |before| reader.sign(before));

    if before == b':' {
        return None;
    }

    if named {
        reader.add(
            name,
            DefKind::Type,
            &Place {
                local: false,
                ..place.clone()
            },
        );
    }

    let mut brace = name;

    while brace < reader.len() && brace < name + 200 {
        match reader.sign(brace) {
            b'{' => {
                let close = reader.close(brace);
                let owner = named.then(|| reader.range(name));

                if let Some(owner) = owner.clone() {
                    let body = reader.span(brace, close);
                    reader.out.bodies.push((owner, body));
                }

                let place = Place {
                    owner,
                    local: false,
                    ..place.clone()
                };
                return Some((
                    brace,
                    Open {
                        close,
                        class: true,
                        place,
                    },
                ));
            }
            b'(' => brace = reader.close(brace),
            b';' | b'}' => return None,
            _ => {}
        }

        brace += 1;
    }

    None
}

fn constants(reader: &mut Reader, keyword: usize, place: &Place, class: bool) {
    let mut index = keyword + 1;

    while index < reader.len().min(keyword + MAX_TOKENS) && !reader.is(index, b';') && reader.spend(1) {
        if reader.is_name(index) && reader.is(index + 1, b'=') {
            if class {
                reader.add_member(index, DefKind::Constant, place);
            } else {
                reader.add(index, DefKind::Constant, place);
            }

            index = reader.expression_end(index + 1);
        } else {
            index += 1;
        }
    }
}

/// `public ?User $user = null;`
fn property(reader: &mut Reader, modifier: usize, place: &Place) {
    for index in modifier + 1..modifier + 10 {
        let word = reader.word(index);

        if word.starts_with('$') {
            // The parameters of a constructor are read with their function.
            if place.owner.is_some() && !place.local {
                let hint = type_before(reader, index);
                reader.add_member(index, DefKind::Variable, place).type_name = hint;
            }

            return;
        }

        if reader.is(index, b'(') || reader.kind(index) == Some(Kind::Keyword) {
            return;
        }
    }
}

/// The places that give a variable its first value.
fn variable(reader: &mut Reader, index: usize, place: &Place) {
    let word = reader.word(index);

    if !word.starts_with('$') || word == "$this" || index == 0 {
        return;
    }

    let before = reader.word(index - 1);
    let assigned = reader.is(index + 1, b'=') && !matches!(reader.sign(index + 2), b'=' | b'>');
    // `foreach ($list as $key => $value)`, `catch (Error $e)`
    let looped = before == "as" || reader.are(index.saturating_sub(2), b"=>") && in_foreach(reader, index);
    let caught = reader.is(index + 1, b')') && reader.kind(index - 1) == Some(Kind::Type);
    let bound = matches!(before, "static" | "global");
    let unpacked = reader.is(index + 1, b',') || reader.is(index + 1, b']');

    if assigned || looped || caught || bound || unpacked && in_pattern(reader, index) {
        reader.add_first_value(index, DefKind::Variable, place);
    }
}

fn in_foreach(reader: &Reader, index: usize) -> bool {
    (index.saturating_sub(6)..index).any(|at| reader.word(at) == "as")
}

/// `[$a, $b] = ...`
fn in_pattern(reader: &Reader, index: usize) -> bool {
    let open = (index.saturating_sub(20)..index)
        .rev()
        .find(|at| reader.is(*at, b'['));

    open.is_some_and(|open| {
        let close = reader.close(open);
        close > index && (reader.is(close + 1, b'=') && !matches!(reader.sign(close + 2), b'=' | b'>'))
    })
}
