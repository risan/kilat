//! What a file defines, and the reader that the parsers of all languages share.

use super::tokens::Token;
use super::{Def, DefKind};
use crate::syntax::Kind;
use std::cell::Cell;
use std::collections::HashSet;
use std::ops::Range;

/// How far all look aheads of one parse may go together, for each token. The most that real code
/// was seen to need is 3.5.
const LOOK_AHEAD: usize = 8;

/// Where an imported name comes from, in the words of the language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    /// `./user`, `App\Models\User`, `crate::store::Store`, `..models` or `example.com/app/db`.
    pub module: String,
    /// The name inside the module, `default` for a default export, None for the module itself.
    pub name: Option<String>,
}

/// No real path is longer. Lists of names repeat their module, so this also bounds the memory.
pub const MAX_MODULE: usize = 500;

#[derive(Clone, Debug)]
pub struct Decl {
    pub name: Range<usize>,
    pub line: usize,
    pub kind: DefKind,
    /// Where the plain name can be used.
    pub scope: Range<usize>,
    /// Defined inside a function: no other file can see it.
    pub local: bool,
    /// Reached through its owner only: `owner.name`.
    pub member: bool,
    /// Shown in the outline.
    pub listed: bool,
    /// The type or object that it belongs to.
    pub owner: Option<Range<usize>>,
    /// The type that is written next to a variable: `x: Type` or `x = new Type`.
    pub type_name: Option<Range<usize>>,
    pub import: Option<Import>,
    /// Marked with `export` in JavaScript.
    pub exported: bool,
}

/// `export { original as name } from 'module'`; no name means `export *`.
#[derive(Clone, Debug)]
pub struct Export {
    pub name: Option<String>,
    pub original: String,
    pub module: Option<String>,
}

#[derive(Default, Debug)]
pub struct Parsed {
    pub decls: Vec<Decl>,
    pub exports: Vec<Export>,
    /// The namespace of a PHP file.
    pub namespace: String,
    /// The `default` in `export default`, for exports without a name.
    pub default_export: Option<Range<usize>>,
    /// The names of types and the bodies with their members.
    pub bodies: Vec<(Range<usize>, Range<usize>)>,
}

impl Parsed {
    pub fn outline(&self) -> Vec<Def> {
        let mut defs: Vec<Def> = self
            .decls
            .iter()
            .filter(|decl| decl.listed && decl.import.is_none())
            .map(|decl| Def {
                name: decl.name.clone(),
                line: decl.line,
                kind: decl.kind,
            })
            .collect();
        defs.sort_by_key(|def| def.name.start);
        defs.dedup_by_key(|def| def.name.start);
        defs
    }
}

/// Where the declarations go that a parser meets.
#[derive(Clone, Debug, Default)]
pub struct Place {
    pub scope: Range<usize>,
    pub local: bool,
    pub owner: Option<Range<usize>>,
}

impl Place {
    /// Inside a function, with names that live between these bytes.
    pub fn function(&self, scope: Range<usize>) -> Self {
        Self {
            scope,
            local: true,
            owner: self.owner.clone(),
        }
    }
}

pub struct Reader<'a> {
    pub text: &'a str,
    pub tokens: &'a [Token],
    /// For each opening bracket the index of its partner, or the count of tokens.
    pairs: Vec<u32>,
    pub out: Parsed,
    /// What is left of `LOOK_AHEAD`.
    budget: Cell<usize>,
    /// Languages without declarations of variables define a name where it gets a value first.
    first_values: HashSet<(usize, &'a str)>,
}

impl<'a> Reader<'a> {
    pub fn new(text: &'a str, tokens: &'a [Token]) -> Self {
        let mut reader = Self {
            text,
            tokens,
            pairs: vec![tokens.len() as u32; tokens.len()],
            out: Parsed::default(),
            budget: Cell::new(LOOK_AHEAD * tokens.len() + 10_000),
            first_values: HashSet::new(),
        };
        reader.pair_brackets();
        reader
    }

    fn pair_brackets(&mut self) {
        let mut open: Vec<(usize, u8)> = Vec::new();
        let mut counts = [0usize; 3];
        let slot = |byte: u8| match byte {
            b'(' => 0,
            b'[' => 1,
            _ => 2,
        };

        for index in 0..self.tokens.len() {
            match self.sign(index) {
                byte @ (b'(' | b'[' | b'{') => {
                    counts[slot(byte)] += 1;
                    open.push((index, byte));
                }
                byte @ (b')' | b']' | b'}') => {
                    let wanted = match byte {
                        b')' => b'(',
                        b']' => b'[',
                        _ => b'{',
                    };

                    if counts[slot(wanted)] == 0 {
                        continue;
                    }

                    // Brackets in between that were never closed end here too.
                    while let Some((at, found)) = open.pop() {
                        counts[slot(found)] -= 1;
                        self.pairs[at] = index as u32;

                        if found == wanted {
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Charges a look ahead over so many tokens. False when the parse has looked far enough: broken
    /// code would else be read from each of its parts to the end.
    pub fn spend(&self, tokens: usize) -> bool {
        let left = self.budget.get();
        self.budget.set(left.saturating_sub(tokens));
        left > 0
    }

    /// The index after the token at `index`, or after its group when it opens one. The end of the
    /// file once the parse has looked far enough.
    pub fn step(&self, index: usize) -> usize {
        if !self.spend(1) {
            return self.len();
        }

        if matches!(self.sign(index), b'(' | b'[' | b'{') {
            self.close(index) + 1
        } else {
            index + 1
        }
    }

    pub fn len(&self) -> usize {
        self.tokens.len()
    }

    /// The byte of a sign, or 0 for a word, a string and the end of the file.
    pub fn sign(&self, index: usize) -> u8 {
        match self.tokens.get(index) {
            Some(token) if matches!(token.kind, Kind::Punctuation | Kind::Operator) => {
                self.text.as_bytes()[token.start as usize]
            }
            _ => 0,
        }
    }

    pub fn is(&self, index: usize, sign: u8) -> bool {
        self.sign(index) == sign
    }

    pub fn are(&self, index: usize, signs: &[u8]) -> bool {
        signs
            .iter()
            .enumerate()
            .all(|(at, sign)| self.is(index + at, *sign))
    }

    pub fn kind(&self, index: usize) -> Option<Kind> {
        self.tokens.get(index).map(|token| token.kind)
    }

    /// The text of the token, or nothing after the end.
    pub fn word(&self, index: usize) -> &'a str {
        self.tokens
            .get(index)
            .map_or("", |token| &self.text[token.start as usize..token.end as usize])
    }

    pub fn is_keyword(&self, index: usize, word: &str) -> bool {
        self.kind(index) == Some(Kind::Keyword) && self.word(index) == word
    }

    /// A name that is not a keyword.
    pub fn is_name(&self, index: usize) -> bool {
        matches!(
            self.kind(index),
            Some(
                Kind::Variable
                    | Kind::Function
                    | Kind::Type
                    | Kind::Constant
                    | Kind::Property
                    | Kind::Attribute
                    | Kind::Tag
            )
        )
    }

    /// The text of a string token without its quotes.
    pub fn string(&self, index: usize) -> Option<&'a str> {
        if self.kind(index) != Some(Kind::String) {
            return None;
        }

        Some(self.word(index).trim_matches(['"', '\'', '`']))
    }

    pub fn range(&self, index: usize) -> Range<usize> {
        self.tokens
            .get(index)
            .map_or(self.text.len()..self.text.len(), |token| {
                token.start as usize..token.end as usize
            })
    }

    pub fn line(&self, index: usize) -> usize {
        self.tokens.get(index).map_or(0, |token| token.line as usize)
    }

    /// The index of the bracket that closes the one at `index`.
    pub fn close(&self, index: usize) -> usize {
        self.pairs.get(index).map_or(self.len(), |pair| *pair as usize)
    }

    /// The bytes from the start of one token to the end of another.
    pub fn span(&self, from: usize, to: usize) -> Range<usize> {
        self.range(from).start..self.range(to).end
    }

    pub fn whole_file(&self) -> Place {
        Place {
            scope: 0..self.text.len(),
            local: false,
            owner: None,
        }
    }

    /// `..a.b` or `App\Models\User` from `start`, with `sign` between the names, and the index
    /// after it.
    pub fn path(&self, start: usize, sign: u8) -> (&'a str, usize) {
        let mut index = start;

        while self.is(index, sign) || self.is_name(index) && (index == start || self.is(index - 1, sign)) {
            index += 1;
        }

        let path = if index > start {
            &self.text[self.span(start, index - 1)]
        } else {
            ""
        };
        (path, index)
    }

    /// After `<...>` when there is one at `index`, else `index`.
    pub fn skip_generics(&self, index: usize) -> usize {
        if !self.is(index, b'<') {
            return index;
        }

        let mut depth = 0;
        let mut at = index;

        while at < self.len() && at < index + 500 && self.spend(1) {
            match self.sign(at) {
                b'<' => depth += 1,
                // The arrow in `<T: Fn() -> U>` is not a bracket.
                b'>' if !matches!(self.sign(at - 1), b'-' | b'=') => depth -= 1,
                b'(' | b'[' | b'{' => at = self.close(at),
                b';' => return index,
                _ => {}
            }

            at += 1;

            if depth == 0 {
                return at;
            }
        }

        index
    }

    /// The end of an expression that starts at `index`: a comma, a semicolon or a closing bracket.
    pub fn expression_end(&self, index: usize) -> usize {
        let mut at = index;

        while at < self.len() && at < index + 5000 {
            if matches!(self.sign(at), b',' | b';' | b')' | b']' | b'}') {
                return at;
            }

            at = self.step(at);
        }

        at.min(self.len())
    }

    /// Adds the name at `index` and returns its declaration.
    pub fn add(&mut self, index: usize, kind: DefKind, place: &Place) -> &mut Decl {
        self.out.decls.push(Decl {
            name: self.range(index),
            line: self.line(index),
            kind,
            scope: place.scope.clone(),
            local: place.local,
            member: false,
            listed: !place.local,
            owner: place.owner.clone(),
            type_name: None,
            import: None,
            exported: false,
        });
        let last = self.out.decls.len() - 1;
        &mut self.out.decls[last]
    }

    pub fn add_member(&mut self, index: usize, kind: DefKind, place: &Place) -> &mut Decl {
        let decl = self.add(index, kind, place);
        decl.member = true;
        decl
    }

    pub fn add_import(&mut self, index: usize, module: &str, name: Option<&str>, place: &Place) {
        if module.len() > MAX_MODULE {
            return;
        }

        let import = Import {
            module: module.to_owned(),
            name: name.map(str::to_owned),
        };
        self.add(index, DefKind::Variable, place).import = Some(import);
    }

    /// Adds the `T` and `U` of `<T, U extends V>`, or of `[T any]` in Go.
    pub fn add_type_parameters(&mut self, open: usize, place: &Place) {
        let end = match self.sign(open) {
            b'<' => self.skip_generics(open),
            b'[' => self.close(open),
            _ => return,
        };
        let mut depth = 0;

        for index in open..end {
            if !self.spend(1) {
                break;
            }

            match self.sign(index) {
                b'<' | b'(' | b'[' | b'{' => depth += 1,
                b'>' | b')' | b']' | b'}' => depth -= 1,
                0 if depth == 1
                    && self.kind(index) == Some(Kind::Type)
                    && (index == open + 1 || self.is(index - 1, b',')) =>
                {
                    self.add(index, DefKind::Type, place);
                }
                _ => {}
            }
        }
    }

    /// Adds a variable unless this scope already has one with the same name.
    pub fn add_first_value(&mut self, index: usize, kind: DefKind, place: &Place) {
        if self.first_values.insert((place.scope.start, self.word(index))) {
            let hint = self.type_after(index);
            self.add(index, kind, place).type_name = hint;
        }
    }

    /// The type in `name: Type`, `name = new Type`, `name = Type(...)` or `name = &Type{...}`.
    pub fn type_after(&self, index: usize) -> Option<Range<usize>> {
        let mut at = index + 1;

        loop {
            // The members of a box are those of what is in it.
            let boxed = matches!(
                self.word(at),
                "Arc" | "Rc" | "Box" | "Optional" | "Readonly" | "Partial"
            );

            if boxed && at > index + 1 && matches!(self.sign(at + 1), b'<' | b'[') {
                at += 2;
            } else if self.is_before_type(at) {
                at += 1;
            } else {
                break;
            }
        }

        (at > index + 1 && self.kind(at) == Some(Kind::Type)).then(|| self.range(at))
    }

    fn is_before_type(&self, index: usize) -> bool {
        matches!(self.sign(index), b':' | b'=' | b'&' | b'*' | b'?' | b'!')
            || matches!(self.word(index), "new" | "mut" | "dyn")
            || self.kind(index) == Some(Kind::Attribute)
    }
}
