//! JavaScript and TypeScript.

use super::DefKind;
use super::parsed::{Export, MAX_MODULE, Place, Reader};
use crate::syntax::Kind;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Context {
    /// The file, a block, a function or a namespace.
    Statements,
    Class,
    /// An interface or an object type.
    Shape,
    Enum,
    Object,
    /// Parentheses and square brackets.
    Group,
}

#[derive(Clone, Debug)]
struct Open {
    close: usize,
    context: Context,
    place: Place,
    /// The place of the function around, where `var` puts its names.
    function: Place,
}

/// How deep patterns may nest before the rest is ignored.
const MAX_DEPTH: usize = 30;

struct Parser<'r, 'a> {
    reader: &'r mut Reader<'a>,
    stack: Vec<Open>,
    /// Braces whose meaning was clear from what came before them.
    planned: HashMap<usize, (Context, Place)>,
}

pub fn parse(reader: &mut Reader) {
    let file = Open {
        close: usize::MAX,
        context: Context::Statements,
        place: reader.whole_file(),
        function: reader.whole_file(),
    };
    let mut parser = Parser {
        reader,
        stack: vec![file],
        planned: HashMap::new(),
    };

    for index in 0..parser.reader.len() {
        parser.step(index);
    }
}

impl Parser<'_, '_> {
    fn step(&mut self, index: usize) {
        while self.stack.len() > 1 && self.top().close <= index {
            self.stack.pop();
        }

        match self.reader.sign(index) {
            b'{' => self.open_brace(index),
            b'(' => {
                self.arrow_function(index);
                self.open_group(index);
            }
            b'[' => self.open_group(index),
            0 => self.word(index),
            _ => {}
        }
    }

    fn top(&self) -> &Open {
        &self.stack[self.stack.len() - 1]
    }

    fn place(&self) -> Place {
        self.top().place.clone()
    }

    fn open_group(&mut self, index: usize) {
        self.stack.push(Open {
            close: self.reader.close(index),
            context: Context::Group,
            ..self.top().clone()
        });
    }

    fn open_brace(&mut self, index: usize) {
        let close = self.reader.close(index);
        let planned = self.planned.remove(&index);
        let function = match &planned {
            // The body of a function or of a namespace.
            Some((Context::Statements, place)) => place.clone(),
            _ => self.top().function.clone(),
        };

        let (context, place) = planned.unwrap_or_else(|| {
            let mut place = self.place();
            let value = index > 0
                && (matches!(
                    self.reader.sign(index - 1),
                    b'=' | b'(' | b',' | b':' | b'[' | b'?' | b'|' | b'&'
                ) || matches!(self.reader.word(index - 1), "return" | "default"));

            if value {
                return (Context::Object, place);
            }

            place.scope = self.reader.span(index, close);
            place.local = true;
            (Context::Statements, place)
        });

        self.stack.push(Open {
            close,
            context,
            place,
            function,
        });
    }

    fn word(&mut self, index: usize) {
        if self.starts_member(index) && self.member(index) {
            return;
        }

        let keyword = self.reader.kind(index) == Some(Kind::Keyword);
        let first = self.reader.out.decls.len();

        match self.reader.word(index) {
            "import" if keyword => self.import(index),
            "export" if keyword => self.export(index),
            "function" if keyword => self.function(index),
            "const" | "let" | "var" if keyword => self.variables(index),
            "class" if keyword => self.shape(index, Context::Class),
            "interface" if keyword => self.shape(index, Context::Shape),
            "enum" if keyword => self.shape(index, Context::Enum),
            "namespace" | "module" if keyword => self.namespace(index),
            "type" if keyword => self.type_alias(index),
            "catch" if keyword && self.reader.is(index + 1, b'(') => {
                let close = self.reader.close(index + 1);
                let end = self.body_end(close + 1);
                let place = self.place().function(self.reader.span(index + 1, end));
                self.bind(index + 2, close, &place, 0);
            }
            _ if self.reader.is_name(index) => self.name(index),
            _ => {}
        }

        if keyword && self.reader.out.decls.len() > first && self.is_exported(index) {
            for decl in &mut self.reader.out.decls[first..] {
                decl.exported = !decl.local;
            }
        }
    }

    /// Whether `export` stands before the keyword of a declaration.
    fn is_exported(&self, keyword: usize) -> bool {
        let mut words = (keyword.saturating_sub(5)..keyword)
            .rev()
            .map(|at| self.reader.word(at));
        let modifier = |word: &str| matches!(word, "default" | "declare" | "abstract" | "async" | "const");
        words.find(|word| !modifier(word)) == Some("export")
    }

    /// Whether a function or a class is a value: only the code inside knows its name then.
    fn is_expression(&self, keyword: usize) -> bool {
        let Some(before) = keyword.checked_sub(1) else {
            return false;
        };
        let before = before.saturating_sub(usize::from(self.reader.word(before) == "async"));

        match self.reader.sign(before) {
            b'=' | b'(' | b',' | b':' | b'?' | b'!' | b'&' | b'|' | b'[' => true,
            b'>' => before > 0 && self.reader.is(before - 1, b'='),
            0 => {
                // `(): void` may end the line above when there are no semicolons.
                self.reader.line(before) == self.reader.line(keyword)
                    && matches!(
                        self.reader.word(before),
                        "return" | "new" | "typeof" | "void" | "yield" | "await"
                    )
            }
            _ => false,
        }
    }

    /// `x => ...`, `exports.name = ...` and `object.name = function`.
    fn name(&mut self, index: usize) {
        let reader = &mut *self.reader;

        if reader.are(index + 1, b"=>") {
            let end = expression_or_body_end(reader, index + 3);
            let place = self.stack[self.stack.len() - 1]
                .place
                .function(reader.span(index, end));
            reader.add(index, DefKind::Variable, &place);
            self.plan_function(index + 3, &place);
            return;
        }

        if index < 2
            || !reader.is(index - 1, b'.')
            || !reader.is(index + 1, b'=')
            || reader.is(index + 2, b'=')
        {
            return;
        }

        let owner = reader.word(index - 2);

        if owner == "module" && reader.word(index) == "exports" && reader.is_name(index + 2) {
            let original = reader.word(index + 2).to_owned();
            reader.out.exports.push(Export {
                name: Some("default".into()),
                original,
                module: None,
            });
        } else if owner == "exports" {
            let place = reader.whole_file();
            let kind = if self.is_function(index + 2) {
                DefKind::Function
            } else {
                DefKind::Variable
            };
            self.reader.add(index, kind, &place);
        } else if self.is_function(index + 2) {
            let place = Place {
                owner: Some(self.reader.range(index - 2)),
                ..self.place()
            };
            self.reader.add_member(index, DefKind::Method, &place).local = false;
        }
    }

    /// Whether a member of a class, a shape, an enum or an object may start here.
    fn starts_member(&self, index: usize) -> bool {
        let context = self.top().context;

        if matches!(context, Context::Statements | Context::Group) || index == 0 {
            return false;
        }

        let before = self.reader.sign(index - 1);

        // `*items() {}`
        if before == b'*' && self.reader.is(index + 1, b'(') {
            return true;
        }

        match context {
            Context::Object | Context::Enum => matches!(before, b'{' | b','),
            _ => {
                let new_line = self.reader.line(index) > self.reader.line(index - 1);
                matches!(before, b'{' | b'}' | b';' | b',')
                    || new_line && (before == 0 || matches!(before, b')' | b']' | b'>'))
            }
        }
    }

    /// Reads a member with its modifiers. False when this is something else.
    fn member(&mut self, start: usize) -> bool {
        let context = self.top().context;
        let place = self.place();
        let mut index = start;

        while index < start + 10
            && (self.reader.is(index, b'*')
                || is_modifier(self.reader.word(index))
                    && !matches!(
                        self.reader.sign(index + 1),
                        b'(' | b':' | b'=' | b';' | b',' | b'?' | b'<' | b'}'
                    ))
        {
            index += 1;
        }

        let quoted = self.reader.kind(index) == Some(Kind::String);

        if self.reader.sign(index) != 0 || index >= self.reader.len() || quoted {
            return false;
        }

        if context == Context::Enum {
            self.reader.add_member(index, DefKind::Constant, &place);
            return true;
        }

        let parameters = self.reader.skip_generics(index + 1);

        if self.reader.is(parameters, b'(') {
            // `if (` in a block that looked like an object.
            if self.reader.kind(index) == Some(Kind::Keyword) {
                return false;
            }

            self.reader.add_member(index, DefKind::Method, &place);
            self.signature(index + 1, &place, context == Context::Class);
            return true;
        }

        let value = match self.reader.sign(index + 1) {
            b':' if context == Context::Object => index + 2,
            b'=' if context == Context::Class => index + 2,
            b':' | b'?' | b'!' | b';' if context != Context::Object => {
                if context == Context::Class {
                    self.value_after_type(index + 1)
                } else {
                    self.reader.len()
                }
            }
            _ if context == Context::Class && self.reader.line(index + 1) > self.reader.line(index) => {
                self.reader.len()
            }
            _ => return false,
        };

        if self.is_function(value) {
            self.reader.add_member(index, DefKind::Method, &place);
            return true;
        }

        if context == Context::Object && place.local {
            return true;
        }

        let hint = self.reader.type_after(index);
        let decl = self.reader.add_member(index, DefKind::Variable, &place);
        decl.listed &= context != Context::Object;
        decl.type_name = hint;

        if context == Context::Object && self.reader.is(value, b'{') {
            let place = Place {
                owner: Some(self.reader.range(index)),
                ..place
            };
            self.planned.insert(value, (Context::Object, place));
        }

        true
    }

    /// The type parameters and the parameters from `start`, and the body after them.
    fn signature(&mut self, start: usize, place: &Place, properties: bool) {
        let open = self.reader.skip_generics(start);
        let close = self.reader.close(open);
        let body = self.find_body(close + 1);
        let end = body.map_or(close, |body| self.reader.close(body));
        let inner = place.function(self.reader.span(start, end));
        self.reader.add_type_parameters(start, &inner);

        if properties {
            self.parameter_properties(open, close, place);
        }

        self.bind(open + 1, close, &inner, 0);

        if let Some(body) = body {
            self.planned.insert(body, (Context::Statements, inner));
        }
    }

    /// `constructor(private name: string)` defines a field too.
    fn parameter_properties(&mut self, open: usize, close: usize, place: &Place) {
        for index in open + 1..close.min(open + 200) {
            let modifier = matches!(
                self.reader.word(index),
                "public" | "private" | "protected" | "readonly"
            );

            if modifier && self.reader.is_name(index + 1) {
                let hint = self.reader.type_after(index + 1);
                self.reader
                    .add_member(index + 1, DefKind::Variable, place)
                    .type_name = hint;
            }
        }
    }

    /// The brace of a function body, after an optional return type.
    fn find_body(&self, start: usize) -> Option<usize> {
        if self.reader.is(start, b'{') {
            return Some(start);
        }

        if !self.reader.is(start, b':') {
            return None;
        }

        let mut index = start + 1;

        while index < self.reader.len() && index < start + 200 {
            match self.reader.sign(index) {
                b'{' if matches!(
                    self.reader.sign(index - 1),
                    b':' | b'|' | b'&' | b'<' | b',' | b'>'
                ) =>
                {
                    let arrow = self.reader.is(index - 1, b'>') && !self.reader.is(index - 2, b'=');

                    if arrow {
                        return Some(index);
                    }

                    index = self.reader.close(index);
                }
                b'{' => return Some(index),
                b'(' | b'[' => index = self.reader.close(index),
                b';' | b'}' | b')' => return None,
                _ => {}
            }

            index += 1;
        }

        None
    }

    fn body_end(&self, body: usize) -> usize {
        if self.reader.is(body, b'{') {
            self.reader.close(body)
        } else {
            expression_end(self.reader, body)
        }
    }

    fn plan_function(&mut self, body: usize, place: &Place) {
        if self.reader.is(body, b'{') {
            self.planned.insert(body, (Context::Statements, place.clone()));
        }
    }

    fn arrow_function(&mut self, open: usize) {
        let close = self.reader.close(open);

        let Some(body) = self.arrow_body(close) else {
            return;
        };
        let end = expression_or_body_end(self.reader, body);
        let place = self.place().function(self.reader.span(open, end));
        self.bind(open + 1, close, &place, 0);
        self.plan_function(body, &place);
    }

    /// What follows `=>` after the parenthesis at `close`, past an optional return type.
    fn arrow_body(&self, close: usize) -> Option<usize> {
        if self.reader.are(close + 1, b"=>") {
            return Some(close + 3);
        }

        if !self.reader.is(close + 1, b':') {
            return None;
        }

        let mut index = close + 2;

        while index < close + 60 {
            match self.reader.sign(index) {
                b'=' if self.reader.is(index + 1, b'>') => return Some(index + 2),
                b'(' | b'[' | b'{' => index = self.reader.close(index),
                b';' | b',' | b')' | b'}' | b'=' => return None,
                _ => {}
            }

            index += 1;
        }

        None
    }

    /// Whether the value at `index` is a function.
    fn is_function(&self, index: usize) -> bool {
        let start = if self.reader.word(index) == "async" {
            index + 1
        } else {
            index
        };

        if self.reader.is_keyword(start, "function") {
            return true;
        }

        let open = self.reader.skip_generics(start);

        if self.reader.is(open, b'(') {
            return self.arrow_body(self.reader.close(open)).is_some();
        }

        self.reader.sign(start) == 0 && self.reader.are(start + 1, b"=>")
    }

    fn function(&mut self, index: usize) {
        let name = index + 1 + usize::from(self.reader.is(index + 1, b'*'));
        let named = self.reader.is_name(name);
        let start = name + usize::from(named);
        let place = self.place();

        if named && self.is_expression(index) {
            let close = self.reader.close(self.reader.skip_generics(start));
            let end = self
                .find_body(close + 1)
                .map_or(close, |body| self.reader.close(body));
            let own = place.function(self.reader.span(name, end));
            self.reader.add(name, DefKind::Function, &own);
        } else if named {
            self.reader.add(name, DefKind::Function, &place);
        }

        if self.reader.is(self.reader.skip_generics(start), b'(') {
            self.signature(start, &place, false);
        }
    }

    /// `const a = 1, { b, c: [d] } = e`
    fn variables(&mut self, keyword: usize) {
        let constant = self.reader.word(keyword) == "const";
        let var = self.reader.word(keyword) == "var";
        let mut place = if var {
            self.top().function.clone()
        } else {
            self.place()
        };

        // `for (const x of list) { ... }`
        if !var && keyword >= 2 && self.reader.is(keyword - 1, b'(') {
            let close = self.reader.close(keyword - 1);
            place = place.function(self.reader.span(keyword, self.body_end(close + 1)));
        }

        let mut index = keyword + 1;

        while self.reader.spend(1) {
            if self.reader.is_name(index) {
                self.variable(index, constant, &place);
            } else if matches!(self.reader.sign(index), b'{' | b'[') {
                let close = self.reader.close(index);

                if let Some(module) = self.required(close + 2) {
                    self.import_names(index + 1, close, &module, &place);
                } else {
                    self.bind(index, close + 1, &place, 0);
                }
            } else {
                return;
            }

            let Some(comma) = self.next_declarator(index) else {
                return;
            };
            index = comma + 1;
        }
    }

    fn variable(&mut self, index: usize, constant: bool, place: &Place) {
        let value = self.value_after_type(index + 1);

        if let Some(module) = self.required(value) {
            self.reader.add_import(index, &module, Some("default"), place);
            return;
        }

        let kind = match () {
            () if self.is_function(value) => DefKind::Function,
            () if constant => DefKind::Constant,
            () => DefKind::Variable,
        };
        let hint = self
            .reader
            .type_after(index)
            .or_else(|| self.reader.type_after(value.max(1) - 1));
        self.reader.add(index, kind, place).type_name = hint;

        if self.reader.is(value, b'{') {
            let place = Place {
                owner: Some(self.reader.range(index)),
                ..place.clone()
            };
            self.planned.insert(value, (Context::Object, place));
        }
    }

    /// The index after the `=`, with the `: Type` before it left out.
    fn value_after_type(&self, start: usize) -> usize {
        let mut index = start;

        while index < self.reader.len() && index < start + 200 {
            match self.reader.sign(index) {
                b'=' if !self.reader.is(index + 1, b'>') => return index + 1,
                b'(' | b'[' | b'{' => index = self.reader.close(index),
                b';' | b')' | b'}' => break,
                0 if index == start => break,
                _ => {}
            }

            index += 1;
        }

        self.reader.len()
    }

    /// The comma before the next variable of the same `const`.
    fn next_declarator(&self, start: usize) -> Option<usize> {
        let mut index = start;
        let mut generics = true;

        while index < self.reader.len().min(start + 2000) && self.reader.spend(1) {
            if index > start && ends_statement(self.reader, index - 1, index) {
                return None;
            }

            match self.reader.sign(index) {
                b'(' | b'[' | b'{' => index = self.reader.close(index),
                // `a: Map<string, number>` has a comma too.
                b'<' if generics => {
                    let after = self.reader.skip_generics(index);
                    // Once is enough to find that nothing closes.
                    generics = after > index;
                    index = after.max(index + 1) - 1;
                }
                b',' => return Some(index),
                b';' | b')' | b']' | b'}' => return None,
                _ => {}
            }

            index += 1;
        }

        None
    }

    /// The module in `require('module')`.
    fn required(&self, index: usize) -> Option<String> {
        if self.reader.word(index) != "require" || !self.reader.is(index + 1, b'(') {
            return None;
        }

        self.reader.string(index + 2).map(str::to_owned)
    }

    /// Adds the names in a list of parameters or a pattern between two tokens.
    fn bind(&mut self, start: usize, end: usize, place: &Place, depth: usize) {
        let mut index = start;

        while index < end && depth < MAX_DEPTH && self.reader.spend(1) {
            while self.reader.kind(index) == Some(Kind::Keyword)
                || self.reader.is(index, b'.')
                || self.reader.kind(index) == Some(Kind::Attribute)
                || self.reader.is(index, b'(') && index > start
            {
                // `@Inject(TOKEN) name`: decorators may have arguments.
                index = if self.reader.is(index, b'(') {
                    self.reader.close(index) + 1
                } else {
                    index + 1
                };
            }

            if index >= end {
                return;
            }

            match self.reader.sign(index) {
                b'{' => self.bind_object(index + 1, self.reader.close(index).min(end), place, depth + 1),
                b'[' => self.bind(index + 1, self.reader.close(index).min(end), place, depth + 1),
                0 if self.reader.is_name(index) => {
                    let hint = self.reader.type_after(index);
                    self.reader.add(index, DefKind::Variable, place).type_name = hint;
                }
                _ => {}
            }

            index = self.next_item(index, end);
        }
    }

    fn bind_object(&mut self, start: usize, end: usize, place: &Place, depth: usize) {
        let mut index = start;

        while index < end && depth < MAX_DEPTH && self.reader.spend(1) {
            while self.reader.is(index, b'.') {
                index += 1;
            }

            if self.reader.is(index + 1, b':') {
                self.bind(
                    index + 2,
                    self.next_item(index + 2, end).max(index + 3) - 1,
                    place,
                    depth + 1,
                );
            } else if self.reader.is_name(index) {
                self.reader.add(index, DefKind::Variable, place);
            }

            index = self.next_item(index, end);
        }
    }

    /// The index after the next comma that is not inside brackets.
    fn next_item(&self, start: usize, end: usize) -> usize {
        let mut index = start;
        let mut generics = true;

        while index < end && self.reader.spend(1) {
            match self.reader.sign(index) {
                b',' => return index + 1,
                b'(' | b'[' | b'{' => index = self.reader.close(index),
                b'<' if generics => {
                    let after = self.reader.skip_generics(index);
                    // Once is enough to find that nothing closes.
                    generics = after > index;
                    index = after.max(index + 1) - 1;
                }
                _ => {}
            }

            index += 1;
        }

        end + 1
    }

    fn import(&mut self, keyword: usize) {
        let place = self.reader.whole_file();
        let limit = self.reader.len().min(keyword + 2000);

        let Some(from) = (keyword + 1..limit)
            .take_while(|at| !self.reader.is(*at, b';') && !self.reader.is_keyword(*at, "import"))
            .find(|at| self.reader.is_keyword(*at, "from"))
        else {
            return;
        };

        let Some(module) = self.reader.string(from + 1).map(str::to_owned) else {
            return;
        };
        let mut index = keyword + 1;

        while index < from {
            if self.reader.is(index, b'{') {
                let close = self.reader.close(index).min(from);
                self.import_names(index + 1, close, &module, &place);
                index = close;
            } else if self.reader.is(index, b'*') {
                self.reader.add_import(index + 2, &module, None, &place);
                index += 2;
            } else if self.reader.is_name(index) {
                self.reader.add_import(index, &module, Some("default"), &place);
            }

            index += 1;
        }
    }

    /// `a, b as c, type D` or the pattern of a `require`: `a, b: c`.
    fn import_names(&mut self, start: usize, end: usize, module: &str, place: &Place) {
        let mut index = start;

        while index < end {
            if self.reader.is_keyword(index, "type") && !self.reader.is(index + 1, b',') {
                index += 1;
            }

            let next = self.next_item(index, end);
            let renamed = self.reader.word(index + 1) == "as" || self.reader.is(index + 1, b':');
            let local = if renamed && index + 2 < end {
                index + 2
            } else {
                index
            };

            if self.reader.sign(local) == 0 && local < end {
                self.reader
                    .add_import(local, module, Some(self.reader.word(index)), place);
            }

            index = next;
        }
    }

    fn export(&mut self, keyword: usize) {
        let next = keyword + 1;

        if self.reader.is(next, b'*') {
            let named = self.reader.word(next + 1) == "as";
            let from = if named { next + 3 } else { next + 1 };
            let module = self.reader.string(from + 1).map(str::to_owned);
            let name = named.then(|| self.reader.word(next + 2).to_owned());

            if module.is_some() {
                self.reader.out.exports.push(Export {
                    name,
                    original: String::new(),
                    module,
                });
            }

            return;
        }

        if self.reader.is(next, b'{') {
            self.export_names(next);
            return;
        }

        if self.reader.word(next) != "default" {
            return;
        }

        self.reader.out.default_export = Some(self.reader.range(next));
        let mut index = next + 1;

        while matches!(
            self.reader.word(index),
            "async" | "function" | "class" | "abstract"
        ) || self.reader.is(index, b'*')
        {
            index += 1;
        }

        if self.reader.is_name(index)
            && !(index == next + 1 && matches!(self.reader.sign(index + 1), b'(' | b'.'))
        {
            let original = self.reader.word(index).to_owned();
            self.reader.out.exports.push(Export {
                name: Some("default".into()),
                original,
                module: None,
            });
        }
    }

    /// `export { a, b as c } from 'module'`
    fn export_names(&mut self, open: usize) {
        let close = self.reader.close(open);
        let module = (self.reader.word(close + 1) == "from")
            .then(|| self.reader.string(close + 2))
            .flatten()
            .filter(|module| module.len() <= MAX_MODULE);
        let mut index = open + 1;

        while index < close {
            if self.reader.is_keyword(index, "type") && !self.reader.is(index + 1, b',') {
                index += 1;
            }

            let original = self.reader.word(index).to_owned();
            let renamed = self.reader.word(index + 1) == "as";
            let name = if renamed {
                self.reader.word(index + 2).to_owned()
            } else {
                original.clone()
            };
            let module = module.map(str::to_owned);

            if index < close {
                self.reader.out.exports.push(Export {
                    name: Some(name),
                    original,
                    module,
                });
            }

            index = self.next_item(index, close);
        }
    }

    /// A class, an interface or an enum with its body.
    fn shape(&mut self, keyword: usize, context: Context) {
        let name = keyword + 1;
        let named = self.reader.is_name(name);
        let place = self.place();

        let expression = named && self.is_expression(keyword);

        if named && !expression {
            self.reader.add(name, DefKind::Type, &place);
        }

        let mut index = name;
        let mut generics = true;

        while index < self.reader.len() && index < name + 300 {
            match self.reader.sign(index) {
                b'{' => {
                    let inner = place.function(self.reader.span(name, self.reader.close(index)));
                    self.reader.add_type_parameters(name + 1, &inner);

                    if expression {
                        self.reader.add(name, DefKind::Type, &inner);
                    }

                    self.plan_body(index, named.then_some(name), context);
                    return;
                }
                b'<' if generics => {
                    let after = self.reader.skip_generics(index);
                    // Once is enough to find that nothing closes.
                    generics = after > index;
                    index = after.max(index + 1) - 1;
                }
                b'(' => index = self.reader.close(index),
                b';' | b'}' => return,
                _ => {}
            }

            index += 1;
        }
    }

    fn plan_body(&mut self, brace: usize, name: Option<usize>, context: Context) {
        let owner = name.map(|name| self.reader.range(name));
        let place = Place {
            owner: owner.clone(),
            ..self.place()
        };

        if let Some(owner) = owner {
            let body = self.reader.span(brace, self.reader.close(brace));
            self.reader.out.bodies.push((owner, body));
        }

        self.planned.insert(brace, (context, place));
    }

    fn namespace(&mut self, keyword: usize) {
        let name = keyword + 1;

        if self.reader.is_name(name) {
            let place = self.place();
            self.reader.add(name, DefKind::Type, &place);
        }

        let brace = name + 1;

        if self.reader.is(brace, b'{') {
            self.planned.insert(brace, (Context::Statements, self.place()));
        }
    }

    fn type_alias(&mut self, keyword: usize) {
        let name = keyword + 1;
        let equals = self.reader.skip_generics(name + 1);

        if !self.reader.is_name(name) || !self.reader.is(equals, b'=') {
            return;
        }

        let place = self.place();
        self.reader.add(name, DefKind::Type, &place);
        let inner = place.function(self.reader.span(name, expression_end(self.reader, equals + 1)));
        self.reader.add_type_parameters(name + 1, &inner);

        if self.reader.is(equals + 1, b'{') {
            self.plan_body(equals + 1, Some(name), Context::Shape);
        }
    }
}

fn expression_or_body_end(reader: &Reader, body: usize) -> usize {
    if reader.is(body, b'{') {
        reader.close(body)
    } else {
        expression_end(reader, body)
    }
}

/// The last token of the expression from `start`, or the sign that stops it.
fn expression_end(reader: &Reader, start: usize) -> usize {
    let mut at = start;

    while at < reader.len() && at < start + 5000 {
        if matches!(reader.sign(at), b',' | b';' | b')' | b']' | b'}') {
            return at;
        }

        let next = reader.step(at);

        if next < reader.len() && ends_statement(reader, next - 1, next) {
            return next - 1;
        }

        at = next;
    }

    at.min(reader.len())
}

/// Whether the line break between two tokens ends the statement, as the automatic semicolons of
/// JavaScript do: not when the line before wants more, or the new one goes on.
fn ends_statement(reader: &Reader, last: usize, next: usize) -> bool {
    // A template over several lines is a string token on each, and only a quote starts a new one.
    if reader.line(next) == reader.line(last)
        || reader.kind(next) == Some(Kind::String) && !reader.word(next).starts_with(['"', '\''])
    {
        return false;
    }

    let wants_more = match reader.sign(last) {
        // `a++` is complete.
        sign @ (b'+' | b'-') => !reader.is(last.wrapping_sub(1), sign),
        // The `>` of a tag and of a type are punctuation, the one of `=>` and `a >` is not.
        b'>' => reader.kind(last) == Some(Kind::Operator),
        0 => matches!(
            reader.word(last),
            "return"
                | "new"
                | "typeof"
                | "void"
                | "delete"
                | "await"
                | "yield"
                | "in"
                | "instanceof"
                | "of"
                | "as"
                | "satisfies"
                | "extends"
                | "keyof"
        ),
        // `a!` in TypeScript is complete.
        b')' | b']' | b'}' | b'!' => false,
        _ => true,
    };
    let goes_on = match reader.sign(next) {
        // `++a`
        sign @ (b'+' | b'-') => !reader.is(next + 1, sign),
        b'!' => reader.is(next + 1, b'='),
        // `{...}` in a JSX element, not a block after a name.
        b'{' => reader.sign(last) != 0 || matches!(reader.kind(last), Some(Kind::Tag | Kind::Attribute)),
        b'~' | b'@' | b'#' => false,
        // The attributes of a tag on lines of their own; decorators are attributes too.
        0 => {
            matches!(
                reader.word(next),
                "in" | "instanceof" | "as" | "satisfies" | "extends"
            ) || reader.kind(next) == Some(Kind::Attribute) && !reader.word(next).starts_with('@')
        }
        _ => true,
    };

    !wants_more && !goes_on
}

fn is_modifier(word: &str) -> bool {
    matches!(
        word,
        "public"
            | "private"
            | "protected"
            | "static"
            | "readonly"
            | "abstract"
            | "override"
            | "declare"
            | "async"
            | "get"
            | "set"
            | "accessor"
    )
}
