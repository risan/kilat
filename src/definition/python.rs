//! Python.

use super::DefKind;
use super::parsed::{Place, Reader};
use crate::syntax::Kind;
use std::cell::OnceCell;

/// So many words and groups may stand between a `def` and its colon.
const MAX_HEAD: usize = 200;

struct Open {
    /// How far the `def` or `class` is indented; its body is indented more.
    indent: usize,
    class: bool,
    place: Place,
}

pub fn parse(reader: &mut Reader) {
    let mut stack: Vec<Open> = Vec::new();
    let file = reader.whole_file();
    // Inside brackets a new line is not a new statement.
    let mut group = 0;
    let lines = OnceCell::new();

    for index in 0..reader.len() {
        let first = index >= group && (index == 0 || reader.line(index) > reader.line(index - 1));

        if first {
            let indent = indent(reader, index);

            while stack.last().is_some_and(|open| open.indent >= indent) {
                stack.pop();
            }
        }

        let (place, class) = stack
            .last()
            .map_or((&file, false), |open| (&open.place, open.class));
        let place = place.clone();

        if matches!(reader.sign(index), b'(' | b'[' | b'{') {
            group = group.max(reader.close(index));
        }

        if reader.kind(index) == Some(Kind::Keyword) {
            match reader.word(index) {
                "def" if reader.is_name(index + 1) => {
                    let place = function(reader, index, &place, class, &lines);
                    stack.push(Open {
                        indent: lines_of(reader, &lines).indent(reader, index),
                        class: false,
                        place,
                    });
                }
                "class" if reader.is_name(index + 1) => {
                    reader.add(index + 1, DefKind::Type, &place);
                    let owner = reader.range(index + 1);
                    let scope = block(reader, index, &lines);
                    reader.out.bodies.push((owner.clone(), scope.clone()));
                    // A method does not see the names of its class without `self`.
                    let place = Place {
                        scope,
                        owner: Some(owner),
                        local: place.local,
                    };
                    stack.push(Open {
                        indent: lines_of(reader, &lines).indent(reader, index),
                        class: true,
                        place,
                    });
                }
                "import" if first => modules(reader, index, &place),
                "from" if first => names_from(reader, index, &place),
                "lambda" => lambda(reader, index, &place),
                "for" => {
                    let scope = enclosing_group(reader, index, lines_of(reader, &lines));
                    let place = scope.map_or(place.clone(), |scope| place.function(scope));
                    targets(reader, index + 1, "in", &place);
                }
                "as" if reader.is_name(index + 1) => {
                    let start = reader.range(index + 1).start;
                    let imported = reader
                        .out
                        .decls
                        .iter()
                        .rev()
                        .take(50)
                        .any(|decl| decl.name.start == start);

                    if !imported {
                        reader.add_first_value(index + 1, DefKind::Variable, &place);
                    }
                }
                "type" if reader.is_name(index + 1) => {
                    reader.add(index + 1, DefKind::Type, &place);
                }
                _ => {}
            }

            continue;
        }

        if first && reader.word(index) == "self" && reader.is(index + 1, b'.') {
            attribute(reader, index + 2, &place);
        } else if first {
            assignment(reader, index, &place, class);
        } else if reader.is_name(index) && reader.are(index + 1, b":=") {
            reader.add_first_value(index, DefKind::Variable, &place);
        }
    }
}

/// The columns before the first word on the line of this token.
fn indent(reader: &Reader, index: usize) -> usize {
    reader.range(index).start - reader.line_start(index)
}

struct Line {
    start: usize,
    indent: usize,
    /// Comments and empty lines end no block.
    code: bool,
    /// The next line with code that is not indented more than this one.
    next: usize,
}

/// Where each line starts and ends a block, read once: heads on one line, and blocks in blocks,
/// would else read the same lines again and again.
struct Lines(Vec<Line>);

fn lines_of<'l>(reader: &Reader, lines: &'l OnceCell<Lines>) -> &'l Lines {
    lines.get_or_init(|| Lines::read(reader.text))
}

impl Lines {
    fn read(text: &str) -> Self {
        let mut lines = Vec::new();
        let mut start = 0;

        for line in text.split_inclusive('\n') {
            let words = line.trim();
            lines.push(Line {
                start,
                indent: line.len() - line.trim_start().len(),
                code: !words.is_empty() && !words.starts_with('#'),
                next: 0,
            });
            start += line.len();
        }

        // The lines below that no line in between is indented less than.
        let mut open: Vec<usize> = Vec::new();

        for index in (0..lines.len()).rev() {
            // An empty line says nothing about where a block ends.
            if !lines[index].code {
                continue;
            }

            while open
                .last()
                .is_some_and(|at| lines[*at].indent > lines[index].indent)
            {
                open.pop();
            }

            lines[index].next = open.last().copied().unwrap_or(lines.len());
            open.push(index);
        }

        Self(lines)
    }

    /// The columns before the first word of the line of this token.
    fn indent(&self, reader: &Reader, index: usize) -> usize {
        let start = reader.range(index).start;
        let after = self.0.partition_point(|line| line.start <= start);
        after.checked_sub(1).map_or(0, |at| self.0[at].indent)
    }

    /// Where the first line with code from `offset` on starts that is indented by `own` at most.
    fn end_of_block(&self, offset: usize, own: usize) -> Option<usize> {
        let mut at = self.0.partition_point(|line| line.start < offset);

        while let Some(line) = self.0.get(at) {
            if !line.code {
                at += 1;
            } else if line.indent > own {
                at = line.next;
            } else {
                return Some(line.start);
            }
        }

        None
    }
}

/// From a `def` or `class` to the end of the lines that are indented more.
fn block(reader: &Reader, keyword: usize, lines: &OnceCell<Lines>) -> std::ops::Range<usize> {
    let lines = lines_of(reader, lines);
    let mut colon = None;
    let mut at = keyword;

    // The head may go on over several lines, down to the closing parenthesis alone.
    for _ in 0..MAX_HEAD {
        match reader.sign(at) {
            b'(' | b'[' | b'{' => at = reader.close(at),
            b':' => {
                colon = Some(reader.range(at).end);
                break;
            }
            _ => {}
        }

        at += 1;
    }

    let start = reader.range(keyword).start;
    // What follows the colon on its line is in the block; without a colon the next line is first.
    let offset = colon.unwrap_or_else(|| {
        let next = lines.0.partition_point(|line| line.start <= start);
        lines.0.get(next).map_or(reader.text.len(), |line| line.start)
    });
    let end = lines.end_of_block(offset, lines.indent(reader, keyword));
    start..end.unwrap_or(reader.text.len())
}

fn function(
    reader: &mut Reader,
    keyword: usize,
    place: &Place,
    class: bool,
    lines: &OnceCell<Lines>,
) -> Place {
    let name = keyword + 1;

    if class {
        reader.add_member(name, DefKind::Method, place);
    } else {
        reader.add(name, DefKind::Function, place);
    }

    let inner = place.function(block(reader, keyword, lines));
    let open = if reader.is(name + 1, b'[') {
        reader.close(name + 1) + 1
    } else {
        name + 1
    };

    if reader.is(open, b'(') {
        parameters(reader, open + 1, reader.close(open), &inner);
    }

    inner
}

fn parameters(reader: &mut Reader, start: usize, end: usize, place: &Place) {
    let mut index = start;

    while index < end {
        while matches!(reader.sign(index), b'*' | b'/' | b',') && index < end && reader.spend(1) {
            index += 1;
        }

        if reader.is_name(index) && index < end {
            reader.add_first_value(index, DefKind::Variable, place);
        }

        while index < end && !reader.is(index, b',') {
            index = reader.step(index);
        }

        index += 1;
    }
}

fn lambda(reader: &mut Reader, keyword: usize, place: &Place) {
    let limit = reader.len().min(keyword + 100);
    let Some(colon) = (keyword..limit).find(|at| reader.is(*at, b':')) else {
        return;
    };
    let mut end = reader.expression_end(colon + 1);

    // Without a bracket or a comma the line ends the lambda.
    let line = reader.line(colon);
    let next = reader.tokens.partition_point(|token| token.line as usize <= line);
    end = end.min(next);

    let place = place.function(reader.span(keyword, end.max(1) - 1));
    parameters(reader, keyword + 1, colon, &place);
}

/// `[x for x in xs]`: the names live between the brackets.
fn enclosing_group(reader: &Reader, index: usize, lines: &Lines) -> Option<std::ops::Range<usize>> {
    if index == 0
        || reader.line(index) > reader.line(index - 1) && indent(reader, index) == lines.indent(reader, index)
    {
        // Still a comprehension when a bracket is open around it.
        let open = (index.saturating_sub(200)..index)
            .rev()
            .find(|at| reader.close(*at) > index && is_open(reader, *at));
        return open.map(|open| reader.span(open, reader.close(open)));
    }

    let open = (index.saturating_sub(500)..index)
        .rev()
        .find(|at| is_open(reader, *at) && reader.close(*at) > index)?;
    Some(reader.span(open, reader.close(open)))
}

fn is_open(reader: &Reader, index: usize) -> bool {
    matches!(reader.sign(index), b'(' | b'[' | b'{')
}

/// Adds the names up to a keyword: `for a, (b, c) in ...`.
fn targets(reader: &mut Reader, start: usize, end: &str, place: &Place) {
    for index in start..reader.len().min(start + 50) {
        if reader.is_keyword(index, end) {
            return;
        }

        if reader.is_name(index) && !reader.is(index + 1, b'.') && !reader.is(index - 1, b'.') {
            reader.add_first_value(index, DefKind::Variable, place);
        }
    }
}

/// `import a.b, c as d`
fn modules(reader: &mut Reader, keyword: usize, place: &Place) {
    let line = reader.line(keyword);
    let mut index = keyword + 1;

    while index < reader.len() && reader.line(index) == line && reader.spend(1) {
        let (module, after) = dotted(reader, index);

        if after == index {
            return;
        }

        if reader.word(after) == "as" {
            reader.add_import(after + 1, &module, None, place);
            index = after + 3;
        } else {
            // `import a.b` binds `a`, but the way to `b` is what a reader wants.
            for at in (index..after).step_by(2) {
                reader.add_import(at, &reader.text[reader.span(index, at)], None, place);
            }

            index = after + 1;
        }
    }
}

/// `a.b.c` or `..a`, and the index after it.
fn dotted(reader: &Reader, start: usize) -> (String, usize) {
    let mut index = start;

    while reader.is(index, b'.') || reader.is_name(index) && (index == start || reader.is(index - 1, b'.')) {
        index += 1;
    }

    if index == start {
        (String::new(), start)
    } else {
        (reader.text[reader.span(start, index - 1)].to_owned(), index)
    }
}

/// `from a.b import c, d as e`
fn names_from(reader: &mut Reader, keyword: usize, place: &Place) {
    let (module, after) = dotted(reader, keyword + 1);

    if reader.word(after) != "import" {
        return;
    }

    for at in keyword + 1..after {
        if reader.is_name(at) {
            // Not a name of this file, but the cursor may be on it.
            reader.add_import(
                at,
                &reader.text[reader.span(keyword + 1, at)],
                None,
                &Place {
                    scope: reader.range(at),
                    ..place.clone()
                },
            );
        }
    }

    let group = reader.is(after + 1, b'(');
    let end = if group {
        reader.close(after + 1)
    } else {
        reader.len()
    };
    let mut index = after + 1 + usize::from(group);

    while index < end && (group || reader.line(index) == reader.line(keyword)) && reader.spend(1) {
        let renamed = reader.word(index + 1) == "as";
        let local = index + if renamed { 2 } else { 0 };

        if reader.is_name(local) || reader.is(local, b'*') {
            reader.add_import(local, &module, Some(reader.word(index)), place);
        }

        index = local + 2;
    }
}

/// `self.name = ...` in a method.
fn attribute(reader: &mut Reader, index: usize, place: &Place) {
    let assigned = reader.is(index + 1, b'=') && !reader.is(index + 2, b'=') || reader.is(index + 1, b':');
    let Some(owner) = place.owner.clone() else {
        return;
    };
    let name = reader.word(index);
    let known = reader.out.decls.iter().rev().take(200).any(|decl| {
        decl.member && decl.owner.as_ref() == Some(&owner) && &reader.text[decl.name.clone()] == name
    });

    if assigned && !known {
        let hint = reader.type_after(index);
        let decl = reader.add_member(index, DefKind::Variable, place);
        decl.local = false;
        decl.listed = true;
        decl.type_name = hint;
    }
}

/// `name = ...`, `name: Type = ...` and `a, b = ...`
fn assignment(reader: &mut Reader, start: usize, place: &Place, class: bool) {
    let mut start = Some(start);

    // `a = b = 1`
    while let Some(target) = start {
        start = assignment_target(reader, target, place, class);
    }
}

/// Adds the names before one `=`. Returns where the next target starts, if there is one.
fn assignment_target(reader: &mut Reader, start: usize, place: &Place, class: bool) -> Option<usize> {
    let line = reader.line(start);
    let annotated = reader.is(start + 1, b':') && reader.is_name(start) && !reader.is(start + 2, b'=');
    let equals = (start..reader.len().min(start + 60))
        .take_while(|at| {
            reader.line(*at) == line && !matches!(reader.sign(*at), b'.' | b'(' | b'{' | b'[' | b':')
        })
        .find(|at| reader.is(*at, b'='));

    let end = match equals {
        Some(at) if !reader.is(at + 1, b'=') && (at == start + 1 || reader.sign(at - 1) == 0) => at,
        _ if annotated => start + 1,
        _ => return None,
    };

    for index in start..end {
        if !reader.is_name(index) {
            continue;
        }

        let kind = if reader.kind(index) == Some(Kind::Constant) {
            DefKind::Constant
        } else {
            DefKind::Variable
        };

        if class {
            let hint = reader.type_after(index);
            reader.add_member(index, kind, place).type_name = hint;
        } else {
            reader.add_first_value(index, kind, place);
        }
    }

    let chained = equals.is_some()
        && reader.line(end + 1) == line
        && reader.is(end + 2, b'=')
        && !reader.is(end + 3, b'=');
    chained.then_some(end + 1)
}
