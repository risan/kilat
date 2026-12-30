//! The steps from a name under the cursor to its definition.

use super::parsed::{Decl, Import};
use super::resolve::{self, Family, family};
use super::scan::{Query, scan};
use super::source::Source;
use super::{DefKind, Location, word_at};
use crate::syntax::{Kind, Lang};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// How many files a chain of re-exports may lead through.
const MAX_HOPS: usize = 8;

pub struct Search<'a> {
    pub root: Option<&'a Path>,
    pub source: &'a Source,
    pub cancel: &'a AtomicBool,
}

/// A name in the place where it is used.
struct Name<'a> {
    text: &'a str,
    offset: usize,
    /// The token that holds it, unless it is in a comment.
    token: Option<usize>,
}

impl Search<'_> {
    pub fn find(&self, offset: usize) -> Vec<Location> {
        let source = self.source;

        if let Some(link) = self.link(offset) {
            return link;
        }

        let token = source.token_at(offset);

        // The declaration itself, or an import to follow.
        let own = source
            .parsed
            .decls
            .iter()
            .find(|decl| decl.name.start <= offset && offset <= decl.name.end);

        if let Some(decl) = own {
            return self.declared(decl);
        }

        if let Some(index) = token
            && source.kind(index) == Some(Kind::String)
        {
            return self.string(index, offset);
        }

        let Some(range) = word_at(source.lang, &source.text, offset) else {
            return Vec::new();
        };
        let name = Name {
            text: source.slice(&range),
            offset: range.start,
            token,
        };

        // Keywords and literals have no definition.
        if token.is_some_and(|index| matches!(source.kind(index), Some(Kind::Keyword | Kind::Number))) {
            return Vec::new();
        }

        match self.owner_token(&name) {
            Some(owner) => self.member(&name, owner),
            None => self.plain(&name),
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn family(&self) -> Family {
        family(self.source.lang)
    }

    fn declared(&self, decl: &Decl) -> Vec<Location> {
        if let Some(import) = &decl.import {
            let found = self.imported(import);

            if !found.is_empty() {
                return found;
            }
        }

        vec![self.source.location(decl)]
    }

    /// Follows an import of this file, into the dependencies if need be.
    fn imported(&self, import: &Import) -> Vec<Location> {
        if let Some(found) = self.follow(&self.source.path, self.source.lang, import, 0) {
            return vec![found];
        }

        let Some(name) = import.name.as_deref().filter(|name| *name != "default") else {
            return Vec::new();
        };
        let folder = match self.family() {
            Family::Web if !import.module.starts_with('.') => {
                resolve::package_folder(self.root, &self.source.path, &import.module)
            }
            Family::Python => {
                let package = import.module.split('.').next().unwrap_or_default();
                let folders = self.source.path.ancestors().skip(1).take(20);
                let sites = folders.filter_map(resolve::site_packages);
                sites
                    .map(|site| site.join(package))
                    .find(|folder| !package.is_empty() && folder.is_dir())
            }
            _ => None,
        };

        let Some(folder) = folder else {
            return Vec::new();
        };
        let query = self.query(name, None);
        let mut found = scan(&folder, &query, true, self.cancel);
        let types = |location: &Location| location.path.to_string_lossy().ends_with(".d.ts");

        if found.iter().any(types) {
            found.retain(types);
        }

        found
    }

    /// The definition behind an import that is written in `file`.
    fn follow(&self, file: &Path, lang: Lang, import: &Import, hops: usize) -> Option<Location> {
        if hops > MAX_HOPS || self.cancelled() {
            return None;
        }

        let name = import.name.as_deref();

        match family(lang) {
            Family::Web => {
                let target = resolve::web_module(self.root, file, &import.module)?;

                match name {
                    Some(name) => self.exported(&target, name, hops),
                    None => Some(file_start(&target)),
                }
            }
            Family::Php => {
                let name = import.module.rsplit('\\').next()?;
                let target = Source::load(&resolve::php_class(self.root, file, &import.module)?)?;
                Some(
                    target
                        .exported(name)
                        .map_or_else(|| target.start(), |decl| target.location(decl)),
                )
            }
            Family::Python => {
                let module = resolve::python_module(self.root, file, &import.module);
                let Some(name) = name else {
                    return module.map(|path| file_start(&path));
                };

                if let Some(found) = module.and_then(|path| self.exported(&path, name, hops)) {
                    return Some(found);
                }

                // `from package import module`
                let dot = if import.module.ends_with('.') { "" } else { "." };
                let path = format!("{}{dot}{name}", import.module);
                resolve::python_module(self.root, file, &path).map(|path| file_start(&path))
            }
            Family::Rust => {
                let (target, rest) = resolve::rust_path(self.root, file, &import.module)?;

                match rest.as_slice() {
                    [] => Some(file_start(&target)),
                    [name] => self.exported(&target, name, hops),
                    [.., owner, name] => {
                        let target = Source::load(&target)?;
                        let found = target
                            .members(name, Some(owner))
                            .next()
                            .map(|decl| target.location(decl));
                        found.or_else(|| target.exported(name).map(|decl| target.location(decl)))
                    }
                }
            }
            Family::Go => {
                let folder = resolve::go_package(self.root, file, &import.module)?;
                resolve::first_go_file(&folder).map(|path| file_start(&path))
            }
            Family::Css | Family::Other => None,
        }
    }

    /// A name that a file exports, through its re-exports.
    fn exported(&self, path: &Path, name: &str, hops: usize) -> Option<Location> {
        if hops > MAX_HOPS || self.cancelled() {
            return None;
        }

        let target = if path == self.source.path {
            None
        } else {
            Some(Source::load(path)?)
        };
        let target = target.as_ref().unwrap_or(self.source);
        let mut original = name;
        let exports = &target.parsed.exports;

        if let Some(export) = exports.iter().find(|export| export.name.as_deref() == Some(name)) {
            if let Some(module) = &export.module {
                let name = (!export.original.is_empty()).then(|| export.original.clone());
                let import = Import {
                    module: module.clone(),
                    name,
                };
                return self.follow(path, target.lang, &import, hops + 1);
            }

            original = &export.original;
        }

        if let Some(decl) = target.exported(original) {
            // A `mod name;` in Rust, or an import that is passed on.
            let passed = decl.import.as_ref().filter(|import| import.module != "self");
            let further = passed.and_then(|import| self.follow(path, target.lang, import, hops + 1));
            return Some(further.unwrap_or_else(|| target.location(decl)));
        }

        if name == "default" {
            return Some(match &target.parsed.default_export {
                Some(range) if target.lang != Lang::Vue => {
                    let line = target.text[..range.start].matches('\n').count();
                    target.location_at(range.start, line, DefKind::Function)
                }
                _ => target.start(),
            });
        }

        let all = exports
            .iter()
            .filter(|export| export.name.is_none())
            .filter_map(|export| export.module.as_ref());

        for module in all {
            let next = resolve::web_module(self.root, path, module);

            if let Some(found) = next.and_then(|next| self.exported(&next, name, hops + 1)) {
                return Some(found);
            }
        }

        self.globs(target, name, hops)
    }

    /// `pub use module::*` in Rust and `from module import *` in Python.
    fn globs(&self, source: &Source, name: &str, hops: usize) -> Option<Location> {
        let imports = source.parsed.decls.iter().filter_map(|decl| decl.import.as_ref());
        let globs = imports.filter(|import| import.name.as_deref() == Some("*"));

        globs.take(20).find_map(|glob| {
            let import = match family(source.lang) {
                Family::Rust => Import {
                    module: format!("{}::{name}", glob.module),
                    name: None,
                },
                _ => Import {
                    module: glob.module.clone(),
                    name: Some(name.to_owned()),
                },
            };
            self.follow(&source.path, source.lang, &import, hops + 1)
        })
    }

    /// A link in Markdown. None when the cursor is not on one.
    fn link(&self, offset: usize) -> Option<Vec<Location>> {
        let source = self.source;

        if source.lang != Lang::Markdown {
            return None;
        }

        let start = source.text[..offset].rfind('\n').map_or(0, |at| at + 1);
        let line = source.text[start..].lines().next().unwrap_or_default();
        let column = offset - start;

        let target = line.match_indices("](").find_map(|(at, _)| {
            let open = line[..at].rfind('[')?;
            let close = at + line[at..].find(')')?;
            (open <= column && column <= close).then(|| &line[at + 2..close])
        });
        // `[name]: address`
        let target = target.or_else(|| {
            let (name, address) = line.split_once("]:")?;
            name.trim_start().starts_with('[').then_some(address)
        })?;
        let address = target.split_whitespace().next()?.trim_matches(['<', '>']);
        let (path, anchor) = address.split_once('#').unwrap_or((address, ""));

        if path.is_empty() {
            return Some(heading(source, anchor).into_iter().collect());
        }

        let path = resolve::linked_file(self.root, &source.path, source.lang, path)?;
        let heading = Source::load(&path)
            .filter(|_| !anchor.is_empty())
            .and_then(|file| heading(&file, anchor));
        Some(vec![heading.unwrap_or_else(|| file_start(&path))])
    }

    /// The path of a file, a module or the names in `class="..."`.
    fn string(&self, index: usize, offset: usize) -> Vec<Location> {
        let source = self.source;
        let text = source.word(index).trim_matches(['"', '\'', '`']);
        let before = |steps: usize| index.checked_sub(steps).map_or("", |index| source.word(index));

        if before(1) == "=" && matches!(before(2), "class" | "className" | "id") {
            return self.style(offset);
        }

        let imported = matches!(before(1), "from" | "import") || matches!(before(2), "import" | "require");
        let relative = text.starts_with(['.', '/', '@', '~']);

        if imported && let Some(path) = resolve::web_module(self.root, &source.path, text) {
            return vec![file_start(&path)];
        }

        if family(source.lang) == Family::Web && !relative && !text.contains(['/', '.']) {
            return Vec::new();
        }

        let file = resolve::linked_file(self.root, &source.path, source.lang, text);
        file.map(|path| file_start(&path)).into_iter().collect()
    }

    /// A class or an id in HTML leads to its selector.
    fn style(&self, offset: usize) -> Vec<Location> {
        let source = self.source;

        let Some(range) = word_at(Lang::Css, &source.text, offset) else {
            return Vec::new();
        };
        let name = source.slice(&range);
        let own = source
            .parsed
            .decls
            .iter()
            .filter(|decl| decl.kind == DefKind::Selector);
        let own: Vec<_> = own
            .filter(|decl| source.is_named(decl, name))
            .map(|decl| source.location(decl))
            .collect();

        if !own.is_empty() {
            return own;
        }

        let query = Query {
            family: Family::Css,
            ..self.query(name, Some(DefKind::Selector))
        };
        self.root
            .map(|root| scan(root, &query, false, self.cancel))
            .unwrap_or_default()
    }

    fn query<'q>(&'q self, name: &'q str, wants: Option<DefKind>) -> Query<'q> {
        Query {
            name,
            family: self.family(),
            wants,
            member: Some(false),
            owner: None,
            from: &self.source.path,
        }
    }

    /// The token before the dot, the arrow or the double colon in front of the name.
    fn owner_token(&self, name: &Name) -> Option<usize> {
        let source = self.source;
        let index = name.token?;
        let before = index.checked_sub(1)?;
        let sign = source.word(before);
        let double = index >= 2 && source.word(index - 2) == sign;

        // `Foo.Bar` in JSX is one token.
        if source.kind(index) == Some(Kind::Tag) {
            return None;
        }

        let signs = match self.family() {
            Family::Web | Family::Go | Family::Python if sign == "." => {
                // `...name` spreads a plain name.
                if double {
                    return None;
                }

                1 + usize::from(index >= 2 && matches!(source.word(index - 2), "?" | "!"))
            }
            Family::Php if sign == ":" && double => 2,
            Family::Php if sign == ">" && index >= 2 && source.word(index - 2) == "-" => {
                2 + usize::from(index >= 3 && source.word(index - 3) == "?")
            }
            Family::Rust if sign == "." && !double => 1,
            Family::Rust if sign == ":" && double => 2,
            _ => return None,
        };

        index.checked_sub(signs + 1)
    }

    /// A name on its own: locals, imports, this file, the project, the dependencies.
    fn plain(&self, name: &Name) -> Vec<Location> {
        let source = self.source;

        if let Some(decl) = source.visible(name.text, name.offset) {
            return self.declared(decl);
        }

        let tag = name
            .token
            .is_some_and(|index| source.kind(index) == Some(Kind::Tag));

        // `<user-card>` in a Vue template is the component `UserCard`.
        if tag && source.lang == Lang::Vue {
            let component = pascal_case(name.text);

            if let Some(decl) = source.visible(&component, name.offset) {
                return self.declared(decl);
            }

            let file = self.component(&component);

            if !file.is_empty() || !name.text.contains('-') && !name.text.starts_with(char::is_uppercase) {
                return file;
            }
        }

        if let Some(found) = self.near(name) {
            return found;
        }

        let own: Vec<_> = self.own_file(name.text).collect();

        if !own.is_empty() {
            return own;
        }

        let wants = self.wanted_kind(name);
        // In a comment or in plain text the name may be anything.
        let member = name.token.map(|_| false);
        self.scan(&Query {
            member,
            ..self.query(name.text, wants)
        })
    }

    fn own_file(&self, name: &str) -> impl Iterator<Item = Location> {
        let decls = self
            .source
            .parsed
            .decls
            .iter()
            .filter(|decl| !decl.local && decl.import.is_none());
        decls
            .filter(move |decl| self.source.is_named(decl, name))
            .map(|decl| self.source.location(decl))
    }

    /// The project, and only after that what it depends on.
    fn scan(&self, query: &Query) -> Vec<Location> {
        let Some(root) = self.root else {
            return Vec::new();
        };
        let found = scan(root, query, false, self.cancel);

        if !found.is_empty() || self.cancelled() || self.family() != Family::Php {
            return found;
        }

        let vendor = root.join("vendor");
        if vendor.is_dir() {
            scan(&vendor, query, true, self.cancel)
        } else {
            found
        }
    }

    /// What the language finds without an import: the same namespace, package or module.
    fn near(&self, name: &Name) -> Option<Vec<Location>> {
        let source = self.source;

        match self.family() {
            Family::Php => {
                let class = self.php_name(name);
                let import = Import {
                    module: class,
                    name: None,
                };
                self.follow(&source.path, source.lang, &import, 0)
                    .map(|found| vec![found])
            }
            Family::Go => {
                let folder = source.path.parent()?;
                self.in_go_package(folder, |file| {
                    file.exported(name.text).map(|decl| file.location(decl))
                })
            }
            Family::Rust | Family::Python => self.globs(source, name.text, 0).map(|found| vec![found]),
            _ => None,
        }
    }

    fn in_go_package(
        &self,
        folder: &Path,
        find: impl Fn(&Source) -> Option<Location>,
    ) -> Option<Vec<Location>> {
        let files = resolve::go_files(folder)
            .into_iter()
            .filter(|path| *path != self.source.path);
        let mut sources = files
            .take_while(|_| !self.cancelled())
            .filter_map(|path| Source::load(&path));
        sources.find_map(|file| find(&file)).map(|found| vec![found])
    }

    /// The full name of a class: `\App\User` as written, `Models\User` through the imports,
    /// `User` in the namespace of the file.
    fn php_name(&self, name: &Name) -> String {
        let source = self.source;
        let mut parts = vec![name.text];
        let mut index = name.token.unwrap_or(0);

        while index >= 2 && source.word(index - 1) == "\\" && source.kind(index - 2) == Some(Kind::Type) {
            index -= 2;
            parts.insert(0, source.word(index));
        }

        let absolute = index >= 1 && source.word(index - 1) == "\\";
        let path = parts.join("\\");

        if absolute {
            return path;
        }

        if parts.len() > 1
            && let Some(import) = source
                .visible(parts[0], name.offset)
                .and_then(|decl| decl.import.as_ref())
        {
            return format!("{}\\{}", import.module, parts[1..].join("\\"));
        }

        format!("{}\\{path}", source.parsed.namespace)
    }

    /// A Vue file that is named like the component, for components that are registered globally.
    fn component(&self, name: &str) -> Vec<Location> {
        let Some(root) = self.root else {
            return Vec::new();
        };
        let file = format!("{name}.vue");
        let walk = ignore::WalkBuilder::new(root).require_git(false).build();
        let entries = walk.take_while(|_| !self.cancelled()).flatten();
        let found = entries.filter(|entry| entry.file_name().to_str() == Some(&file));
        found.map(|entry| file_start(entry.path())).collect()
    }

    fn wanted_kind(&self, name: &Name) -> Option<DefKind> {
        match self.source.kind(name.token?)? {
            Kind::Type => Some(DefKind::Type),
            Kind::Function => Some(DefKind::Function),
            Kind::Attribute if self.family() == Family::Css => Some(DefKind::Selector),
            _ => None,
        }
    }

    /// `owner.name`: the member inside the owner when it is known.
    fn member(&self, name: &Name, owner: usize) -> Vec<Location> {
        let source = self.source;
        let word = source.word(owner);
        let this = matches!(word, "this" | "self" | "$this" | "static" | "cls" | "Self");

        if this && let Some(owner) = source.enclosing_type(name.offset) {
            let own: Vec<_> = source
                .members(name.text, Some(owner))
                .map(|decl| source.location(decl))
                .collect();

            if !own.is_empty() {
                return own.into_iter().take(1).collect();
            }
        }

        let named = matches!(
            source.kind(owner),
            Some(
                Kind::Variable
                    | Kind::Type
                    | Kind::Constant
                    | Kind::Function
                    | Kind::Property
                    | Kind::Keyword
            )
        );
        let mut known = None;

        if named && !this {
            // Rust paths may be long: `crate::store::Store::open`.
            if self.family() == Family::Rust && source.word(owner + 1) == ":" {
                let path = self.rust_path(owner);
                let import = Import {
                    module: format!("{path}::{}", name.text),
                    name: None,
                };

                if let Some(found) = self.follow(&source.path, source.lang, &import, 0) {
                    return vec![found];
                }
            }

            if let Some(found) = self.owned(name, word, name.offset, 0) {
                return found;
            }

            known = Some(word);
        }

        let own: Vec<_> = source
            .members(name.text, None)
            .map(|decl| source.location(decl))
            .collect();

        if !own.is_empty() {
            return own;
        }

        let call = name
            .token
            .is_some_and(|index| source.kind(index) == Some(Kind::Function));
        let wants = call.then_some(DefKind::Method);
        self.scan(&Query {
            member: Some(true),
            owner: known,
            ..self.query(name.text, wants)
        })
    }

    /// The path before `::name`, with an import in place of its first part.
    fn rust_path(&self, last: usize) -> String {
        let source = self.source;
        let mut first = last;

        while first >= 3 && source.word(first - 1) == ":" && source.word(first - 2) == ":" {
            first -= 3;
        }

        let word = source.word(first);
        let offset = source.tokens[first].start as usize;
        let import = source.visible(word, offset).and_then(|decl| decl.import.as_ref());
        let mut path = import.map_or(word, |import| &import.module).to_owned();

        for index in (first + 3..=last).step_by(3) {
            path.push_str("::");
            path.push_str(source.word(index));
        }

        path
    }

    /// The member of a type, an object, a module or a variable with a known type.
    fn owned(&self, name: &Name, owner: &str, offset: usize, depth: usize) -> Option<Vec<Location>> {
        let source = self.source;
        let one = |found: Location| Some(vec![found]);
        let decl = source.visible(owner, offset);

        if let Some(import) = decl.and_then(|decl| decl.import.as_ref()) {
            if self.family() == Family::Go {
                let folder = resolve::go_package(self.root, &source.path, &import.module)?;
                return self.in_go_package(&folder, |file| {
                    file.exported(name.text).map(|decl| file.location(decl))
                });
            }

            let target = self.follow(&source.path, source.lang, import, 0)?;
            let file = Source::load(&target.path)?;
            let module = import.name.is_none() && self.family() != Family::Php;

            if module && let Some(found) = self.exported(&target.path, name.text, 1) {
                return one(found);
            }

            // The import may have another name than the definition.
            let line = file.text.lines().nth(target.line).unwrap_or_default();
            let original = line.get(target.column..).unwrap_or_default();
            let end = original.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'));
            let original = &original[..end.unwrap_or(original.len())];
            let member = file
                .members(name.text, Some(original))
                .next()
                .map(|decl| file.location(decl));
            // `const store = require("./store")` stands for all that the module exports.
            let exported = || self.exported(&target.path, name.text, 1);
            return member
                .or_else(|| self.family().eq(&Family::Web).then(exported).flatten())
                .and_then(one);
        }

        if let Some(found) = source.members(name.text, Some(owner)).next() {
            return one(source.location(found));
        }

        if let Some(hint) = decl.and_then(|decl| decl.type_name.as_ref())
            && depth < 3
        {
            let hint = source.slice(hint);

            if hint != owner {
                return self
                    .owned(name, hint, offset, depth + 1)
                    .or_else(|| self.in_type(name, hint));
            }
        }

        if decl.is_none() {
            self.in_type(name, owner)
        } else {
            None
        }
    }

    /// Finds a type that has no import, and the member in its file.
    fn in_type(&self, name: &Name, owner: &str) -> Option<Vec<Location>> {
        let place = Name {
            text: owner,
            offset: name.offset,
            token: None,
        };

        if !owner.starts_with(char::is_uppercase) {
            return None;
        }

        let found = self.near(&place).or_else(|| {
            let found = scan(
                self.root?,
                &self.query(owner, Some(DefKind::Type)),
                false,
                self.cancel,
            );
            (found.len() == 1).then_some(found)
        })?;
        let file = Source::load(&found.first()?.path)?;
        let decl = file.members(name.text, Some(owner)).next()?;
        Some(vec![file.location(decl)])
    }
}

fn file_start(path: &Path) -> Location {
    let missing = || Location {
        path: PathBuf::from(path),
        line: 0,
        column: 0,
        kind: DefKind::Type,
        preview: String::new(),
    };
    Source::load(path).map_or_else(missing, |source| source.start())
}

/// `my-card` is `MyCard`.
fn pascal_case(name: &str) -> String {
    let parts = name.split(['-', '.']).filter_map(|part| {
        let first = part.chars().next()?;
        Some(
            first
                .to_uppercase()
                .chain(part[first.len_utf8()..].chars())
                .collect::<String>(),
        )
    });
    parts.collect()
}

/// The heading with this anchor, in the way that GitHub makes them.
fn heading(source: &Source, anchor: &str) -> Option<Location> {
    let slug = |text: &str| -> String {
        let lower = text.to_lowercase();
        let kept = lower
            .chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'));
        kept.map(|c| if c == ' ' { '-' } else { c }).collect()
    };
    let decl = source
        .parsed
        .decls
        .iter()
        .find(|decl| slug(source.slice(&decl.name)) == anchor)?;
    Some(source.location(decl))
}
