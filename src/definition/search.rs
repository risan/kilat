//! The steps from a name under the cursor to its definition.

use super::parsed::{Decl, Import};
use super::project::Project;
use super::resolve::{self, Family, family};
use super::scan::{MAX_RESULTS, Query, scan};
use super::source::Source;
use super::{DefKind, Location, word_at};
use crate::syntax::{Kind, Lang};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// How many files a chain of re-exports may lead through.
const MAX_HOPS: usize = 8;

/// How many names or types one lookup may visit in all.
const MAX_VISITS: usize = 1000;

/// The names or types that a lookup went through already. Files that export or extend each other
/// have far more ways through them than names.
#[derive(Default)]
struct Trail {
    seen: HashSet<(PathBuf, String)>,
    hops: usize,
}

impl Trail {
    /// False when there is nothing new to find there. Otherwise `leave` has to follow.
    fn enter(&mut self, path: &Path, name: &str) -> bool {
        let new = self.hops < MAX_HOPS
            && self.seen.len() < MAX_VISITS
            && self.seen.insert((path.to_owned(), name.to_owned()));
        self.hops += usize::from(new);
        new
    }

    fn leave(&mut self) {
        self.hops -= 1;
    }
}

pub struct Search<'a> {
    /// The open folder, where a name is looked for.
    pub root: Option<&'a Path>,
    /// Where an import or a link may lead.
    pub project: &'a Project<'a>,
    pub source: &'a Source,
    pub cancel: &'a AtomicBool,
}

/// What the owner in front of a member tells.
enum Owned {
    Found(Location),
    /// The owner is known, and it is not in this project or its packages.
    External,
    Unknown,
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

        if source.is_style(offset) {
            return self.in_style(&name);
        }

        if self.is_macro(&name) {
            return self.find_macro(&name);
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
        if let Some(found) = self.follow(&self.source.path, self.source.lang, import, &mut Trail::default()) {
            return vec![found];
        }

        let Some(name) = import.name.as_deref().filter(|name| *name != "default") else {
            return Vec::new();
        };
        let folder = match self.family() {
            Family::Web if !import.module.starts_with('.') => {
                resolve::package_folder(self.project, &self.source.path, &import.module)
            }
            Family::Python => {
                let package = import.module.split('.').next().unwrap_or_default();
                let folders = self.project.folders(&self.source.path);
                let sites = folders.filter_map(|folder| resolve::site_packages(self.project, &folder));
                sites
                    .map(|site| site.join(package))
                    .find(|folder| !package.is_empty() && self.project.is_dir(folder))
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
    fn follow(&self, file: &Path, lang: Lang, import: &Import, trail: &mut Trail) -> Option<Location> {
        let name = import.name.as_deref();

        match family(lang) {
            Family::Web => {
                let target = resolve::web_module(self.project, file, &import.module)?;

                match name {
                    Some(name) => self.exported(&target, name, trail),
                    None => Some(file_start(&target)),
                }
            }
            Family::Php => {
                let name = import.module.rsplit('\\').next()?;
                let path = resolve::php_class(self.project, file, &import.module)?;
                self.with_file(&path, |target| {
                    let found = target.exported(name).map(|decl| target.location(decl));
                    Some(found.unwrap_or_else(|| target.start()))
                })
            }
            Family::Python => {
                let module = resolve::python_module(self.project, file, &import.module);
                let Some(name) = name else {
                    return module.map(|path| file_start(&path));
                };

                if let Some(found) = module.and_then(|path| self.exported(&path, name, trail)) {
                    return Some(found);
                }

                // `from package import module`
                let dot = if import.module.ends_with('.') { "" } else { "." };
                let path = format!("{}{dot}{name}", import.module);
                resolve::python_module(self.project, file, &path).map(|path| file_start(&path))
            }
            Family::Rust => {
                let (target, rest) = resolve::rust_path(self.project, file, &import.module)?;

                match rest.as_slice() {
                    [] => Some(file_start(&target)),
                    [name] => self.exported(&target, name, trail),
                    [.., owner, name] => self.with_file(&target, |target| {
                        let member = target.members(name, Some(owner)).next();
                        let decl = member.or_else(|| target.exported(name))?;
                        Some(target.location(decl))
                    }),
                }
            }
            Family::Go => {
                let folder = resolve::go_package(self.project, file, &import.module)?;
                resolve::first_go_file(self.project, &folder).map(|path| file_start(&path))
            }
            Family::Css | Family::Other => None,
        }
    }

    /// A name that a file exports, through its re-exports.
    fn exported(&self, path: &Path, name: &str, trail: &mut Trail) -> Option<Location> {
        if self.cancelled() || !trail.enter(path, name) {
            return None;
        }

        let found = self.with_file(path, |target| self.exported_in(target, name, trail));
        trail.leave();
        found
    }

    /// Calls `use_it` with the file at `path`. The file with the cursor has its unsaved text.
    fn with_file<T>(&self, path: &Path, use_it: impl FnOnce(&Source) -> Option<T>) -> Option<T> {
        if path == self.source.path {
            use_it(self.source)
        } else {
            use_it(&Source::load(path)?)
        }
    }

    fn exported_in(&self, target: &Source, name: &str, trail: &mut Trail) -> Option<Location> {
        let path = &target.path;
        let mut original = name;
        let exports = &target.parsed.exports;
        let export = exports.iter().find(|export| export.name.as_deref() == Some(name));

        if let Some(export) = export {
            if let Some(module) = &export.module {
                let name = (!export.original.is_empty()).then(|| export.original.clone());
                let import = Import {
                    module: module.clone(),
                    name,
                };
                return self.follow(path, target.lang, &import, trail);
            }

            original = &export.original;
        }

        let mut all = exports
            .iter()
            .filter(|export| export.name.is_none())
            .filter_map(|export| export.module.as_ref())
            .peekable();
        let own = target.exported(original);
        // Next to an `export *` a name without `export` is another one that is private.
        let public = own.filter(|decl| decl.exported || export.is_some() || all.peek().is_none());

        if let Some(decl) = public {
            // A `mod name;` in Rust, or an import that is passed on.
            let passed = decl.import.as_ref().filter(|import| import.module != "self");
            let further = passed.and_then(|import| self.follow(path, target.lang, import, trail));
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

        for module in all {
            let next = resolve::web_module(self.project, path, module);

            if let Some(found) = next.and_then(|next| self.exported(&next, name, trail)) {
                return Some(found);
            }
        }

        self.globs(target, name, trail)
            .or_else(|| own.map(|decl| target.location(decl)))
    }

    /// `pub use module::*` in Rust and `from module import *` in Python.
    fn globs(&self, source: &Source, name: &str, trail: &mut Trail) -> Option<Location> {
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
            self.follow(&source.path, source.lang, &import, trail)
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

        let path = resolve::linked_file(self.project, &source.path, source.lang, path)?;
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

        if imported && let Some(path) = resolve::web_module(self.project, &source.path, text) {
            return vec![file_start(&path)];
        }

        if family(source.lang) == Family::Web && !relative && !text.contains(['/', '.']) {
            return Vec::new();
        }

        let file = resolve::linked_file(self.project, &source.path, source.lang, text);
        file.map(|path| file_start(&path)).into_iter().collect()
    }

    /// Variables, mixins and selectors have definitions; properties and most values do not.
    fn in_style(&self, name: &Name) -> Vec<Location> {
        let source = self.source;

        if let Some(decl) = source.visible(name.text, name.offset) {
            return vec![source.location(decl)];
        }

        let kind = name.token.and_then(|index| source.kind(index));

        if matches!(kind, Some(Kind::Property | Kind::Constant | Kind::Tag)) {
            return Vec::new();
        }

        self.scan(&Query {
            family: Family::Css,
            ..self.query(name.text, self.wanted_kind(name))
        })
    }

    /// `name!(...)` in Rust, unless an import says where the macro is.
    fn is_macro(&self, name: &Name) -> bool {
        let Some(index) = name.token.filter(|_| self.family() == Family::Rust) else {
            return false;
        };
        let visible = self
            .source
            .visible(name.text, name.offset)
            .and_then(|decl| decl.import.as_ref());
        let imported = visible.is_some_and(|import| !import.module.starts_with("self::"));

        !imported && self.source.word(index + 1) == "!" && self.source.word(index + 2) != "="
    }

    fn find_macro(&self, name: &Name) -> Vec<Location> {
        let mut found = self.scan(&self.query(name.text, Some(DefKind::Function)));
        found.retain(|location| location.preview.starts_with("macro_rules!"));
        found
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
            .take(MAX_RESULTS)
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
            return vec![found];
        }

        if self.is_php_path(name) {
            return Vec::new();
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
            .take(MAX_RESULTS)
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
        if self.project.is_dir(&vendor) {
            scan(&vendor, query, true, self.cancel)
        } else {
            found
        }
    }

    /// What the language finds without an import: the same namespace, package or module.
    fn near(&self, name: &Name) -> Option<Location> {
        let source = self.source;

        match self.family() {
            Family::Php => {
                let import = Import {
                    module: self.php_name(name),
                    name: None,
                };
                self.follow(&source.path, source.lang, &import, &mut Trail::default())
            }
            Family::Go => self.in_go_package(source.path.parent()?, |file| {
                file.exported(name.text).map(|decl| file.location(decl))
            }),
            Family::Rust | Family::Python => self.globs(source, name.text, &mut Trail::default()),
            _ => None,
        }
    }

    fn in_go_package(&self, folder: &Path, find: impl Fn(&Source) -> Option<Location>) -> Option<Location> {
        let files = resolve::go_files(self.project, folder)
            .into_iter()
            .filter(|path| *path != self.source.path);
        let sources = files
            .take_while(|_| !self.cancelled())
            .filter_map(|path| Source::load(&path));
        sources.into_iter().find_map(|file| find(&file))
    }

    /// Whether this is a part of a PHP namespace, or a class of PHP itself such as `\Exception`.
    fn is_php_path(&self, name: &Name) -> bool {
        let Some(index) = name.token.filter(|_| self.family() == Family::Php) else {
            return false;
        };
        let word = |steps: usize| {
            index
                .checked_sub(steps)
                .map_or("", |index| self.source.word(index))
        };

        self.source.word(index + 1) == "\\" || word(1) == "\\" || word(1) == "namespace"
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
        // Like the scan of the project: no links, which may lead out of it.
        let found = entries.filter(|entry| {
            entry.file_name().to_str() == Some(&file) && entry.file_type().is_some_and(|kind| kind.is_file())
        });
        found
            .take(MAX_RESULTS)
            .map(|entry| file_start(entry.path()))
            .collect()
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
        // `self::name` and `super::name` in Rust are paths of modules.
        let path = self.family() == Family::Rust && source.word(owner + 1) == ":" && word != "Self";
        let this = !path && matches!(word, "this" | "self" | "$this" | "static" | "cls" | "Self");
        let parent = !path && matches!(word, "parent" | "super");
        let mut known = None;

        if this || parent {
            let own = source.enclosing_type(name.offset);
            let found =
                own.and_then(|own| self.inherited(source, own, name.text, parent, &mut Trail::default()));

            if let Some(found) = found {
                return vec![found];
            }
        } else if source
            .kind(owner)
            .is_some_and(|kind| !matches!(kind, Kind::Punctuation | Kind::String))
        {
            // Rust paths may be long: `crate::store::Store::open`.
            if path {
                let module = format!("{}::{}", self.rust_path(owner), name.text);

                if let Some(found) = self.follow(
                    &source.path,
                    source.lang,
                    &Import { module, name: None },
                    &mut Trail::default(),
                ) {
                    return vec![found];
                }
            }

            // In `this.items.get` the owner is a member itself.
            let place = Name {
                text: word,
                offset: name.offset,
                token: Some(owner),
            };
            let decl = match self.owner_token(&place) {
                Some(_) => source.members(word, None).next(),
                None => source.visible(word, name.offset),
            };

            match self.owned(name, word, decl, 0) {
                Owned::Found(found) => return vec![found],
                Owned::External => return Vec::new(),
                Owned::Unknown => known = Some(word),
            }
        }

        let own: Vec<_> = source
            .members(name.text, None)
            // The keys of plain objects are no members of an unknown owner.
            .filter(|decl| decl.listed)
            .take(MAX_RESULTS)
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

    /// A member of a type in this file, or of one that it extends, in whatever file that is.
    fn inherited(
        &self,
        file: &Source,
        owner: &str,
        member: &str,
        skip_own: bool,
        trail: &mut Trail,
    ) -> Option<Location> {
        if !skip_own && let Some(decl) = file.members(member, Some(owner)).next() {
            return Some(file.location(decl));
        }

        if self.cancelled() || !trail.enter(&file.path, owner) {
            return None;
        }

        let found = file
            .parents(owner)
            .into_iter()
            .filter(|parent| *parent != owner)
            .find_map(|parent| {
                let decl = file.exported(parent);

                let target = match decl.map(|decl| decl.import.as_ref()) {
                    Some(None) => return self.inherited(file, parent, member, false, trail),
                    Some(Some(import)) => {
                        self.follow(&file.path, file.lang, import, &mut Trail::default())?
                    }
                    None if file.lang == Lang::Php => {
                        let module = format!("{}\\{parent}", file.parsed.namespace);
                        let import = Import { module, name: None };
                        self.follow(&file.path, file.lang, &import, &mut Trail::default())?
                    }
                    None => return None,
                };
                let next = Source::load(&target.path)?;
                self.inherited(&next, next.name_at(&target), member, false, trail)
            });
        trail.leave();
        found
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
    fn owned(&self, name: &Name, owner: &str, decl: Option<&Decl>, depth: usize) -> Owned {
        let source = self.source;

        if let Some(import) = decl.and_then(|decl| decl.import.as_ref()) {
            return self.in_import(name, import);
        }

        if let Some(found) = self.inherited(source, owner, name.text, false, &mut Trail::default()) {
            return Owned::Found(found);
        }

        if let Some(hint) = decl.and_then(|decl| decl.type_name.as_ref())
            && depth < 3
            && source.slice(hint) != owner
        {
            let hint = source.slice(hint);
            return self.owned(name, hint, source.visible(hint, name.offset), depth + 1);
        }

        if decl.is_none() {
            self.in_type(name, owner)
        } else {
            Owned::Unknown
        }
    }

    fn in_import(&self, name: &Name, import: &Import) -> Owned {
        let source = self.source;

        if self.family() == Family::Go {
            let Some(folder) = resolve::go_package(self.project, &source.path, &import.module) else {
                return Owned::External;
            };
            let find = |file: &Source| file.exported(name.text).map(|decl| file.location(decl));
            return self
                .in_go_package(&folder, find)
                .map_or(Owned::Unknown, Owned::Found);
        }

        let Some(target) = self.follow(&source.path, source.lang, import, &mut Trail::default()) else {
            return Owned::External;
        };
        let Some(file) = Source::load(&target.path) else {
            return Owned::Unknown;
        };
        let exported = || self.exported(&target.path, name.text, &mut Trail::default());
        let member = || {
            self.inherited(
                &file,
                file.name_at(&target),
                name.text,
                false,
                &mut Trail::default(),
            )
        };

        let found = match import.name {
            None if self.family() != Family::Php => exported(),
            // `const store = require("./store")` stands for all that the module exports.
            Some(_) if self.family() == Family::Web => member().or_else(exported),
            _ => member(),
        };
        found.map_or(Owned::Unknown, Owned::Found)
    }

    /// Finds a type that has no import, and the member in its file.
    fn in_type(&self, name: &Name, owner: &str) -> Owned {
        let place = Name {
            text: owner,
            offset: name.offset,
            token: None,
        };

        if !owner.starts_with(char::is_uppercase) {
            return Owned::Unknown;
        }

        let types = || {
            let query = self.query(owner, Some(DefKind::Type));
            self.root.map(|root| scan(root, &query, false, self.cancel))
        };

        let found = match self.near(&place) {
            Some(found) => found,
            None => match types().as_deref() {
                // `Math`, `String` or `Option`: a part of the language.
                Some([]) => return Owned::External,
                Some([found]) => found.clone(),
                _ => return Owned::Unknown,
            },
        };
        let member = Source::load(&found.path).and_then(|file| {
            self.inherited(
                &file,
                file.name_at(&found),
                name.text,
                false,
                &mut Trail::default(),
            )
        });
        member.map_or(Owned::Unknown, Owned::Found)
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
