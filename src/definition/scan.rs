//! Looks for a name in all files of a folder. There is no index: most files are done after a
//! search for the bytes of the name, and only the ones that have it are lexed.

use super::resolve::{Family, family};
use super::source::{MAX_FILE, Source};
use super::{DefKind, Location};
use crate::search::{for_each_path, wsl_files_with};
use crate::syntax::Lang;
use ignore::{WalkBuilder, WalkState};
use memchr::memmem;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// More candidates than this help nobody.
const MAX_RESULTS: usize = 50;

pub struct Query<'a> {
    pub name: &'a str,
    /// Only files of these languages; `Other` takes all.
    pub family: Family,
    /// The kind that fits the use, when it is clear.
    pub wants: Option<DefKind>,
    /// Written after a dot, an arrow or a double colon. None when that is not known.
    pub member: Option<bool>,
    /// The type before the dot.
    pub owner: Option<&'a str>,
    /// The file with the cursor: near definitions come first.
    pub from: &'a Path,
}

struct Candidate {
    location: Location,
    /// The fit decides who stays in the list, the rest only the order.
    fit: u8,
    order: (bool, usize),
}

pub fn scan(folder: &Path, query: &Query, dependencies: bool, cancel: &AtomicBool) -> Vec<Location> {
    let needle = query.name.trim_start_matches(['$', '.', '#', '%', '@']);

    if needle.is_empty() {
        return Vec::new();
    }

    let finder = memmem::Finder::new(needle);
    let found = Mutex::new(Vec::new());
    let look = |path: &Path| {
        let candidates = search_file(path, query, &finder);

        if !candidates.is_empty()
            && let Ok(mut found) = found.lock()
        {
            found.extend(candidates);
        }
    };

    if let Some(files) = wsl_files_with(folder, needle, !dependencies, cancel) {
        for_each_path(&files, || {
            |path| {
                if !cancel.load(Ordering::Relaxed) {
                    look(path);
                }
            }
        });

        return best(found.into_inner().unwrap_or_default());
    }

    let threads = std::thread::available_parallelism().map_or(1, |count| count.get().div_ceil(2));
    let mut walk = WalkBuilder::new(folder);
    walk.threads(threads)
        .max_filesize(Some(MAX_FILE))
        .require_git(false);

    if dependencies {
        walk.standard_filters(false).max_filesize(Some(MAX_FILE));
    }

    walk.build_parallel().run(|| {
        Box::new(|entry| {
            if cancel.load(Ordering::Relaxed) {
                return WalkState::Quit;
            }

            if let Ok(entry) = entry
                && entry.file_type().is_some_and(|kind| kind.is_file())
            {
                look(entry.path());
            }

            WalkState::Continue
        })
    });

    if cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }

    best(found.into_inner().unwrap_or_default())
}

fn best(mut found: Vec<Candidate>) -> Vec<Location> {
    let top = found.iter().map(|candidate| candidate.fit).max().unwrap_or(0);
    found.retain(|candidate| candidate.fit == top);
    // The path keeps the order stable, because the threads finish in any order.
    found.sort_by(|a, b| {
        let place = |candidate: &Candidate| (candidate.location.line, candidate.location.column);
        let path = || a.location.path.cmp(&b.location.path);
        a.order
            .cmp(&b.order)
            .then_with(path)
            .then_with(|| place(a).cmp(&place(b)))
    });
    found.truncate(MAX_RESULTS);
    found.into_iter().map(|candidate| candidate.location).collect()
}

fn fits_language(query: &Query, lang: Lang) -> bool {
    let own = family(lang);

    match query.family {
        Family::Other => own != Family::Other || lang == Lang::Markdown,
        // Vue files and web pages have styles too.
        Family::Css => own == Family::Css || matches!(lang, Lang::Vue | Lang::Html),
        wanted => own == wanted,
    }
}

fn search_file(path: &Path, query: &Query, finder: &memmem::Finder) -> Vec<Candidate> {
    if !fits_language(query, Lang::detect(path, "")) {
        return Vec::new();
    }

    let Some(bytes) = std::fs::read(path)
        .ok()
        .filter(|bytes| finder.find(bytes).is_some())
    else {
        return Vec::new();
    };
    let Some(source) = Source::from_bytes(path, bytes) else {
        return Vec::new();
    };

    let decls = source.parsed.decls.iter();
    let named =
        decls.filter(|decl| !decl.local && decl.import.is_none() && source.is_named(decl, query.name));

    // In other languages `store.open` may well be a function of the module `store`.
    let strict = matches!(query.family, Family::Web | Family::Php);

    named
        .filter(|decl| query.family != Family::Css || decl_is_style(decl.kind, source.lang))
        .filter(|decl| !strict || query.member.is_none_or(|member| member == decl.member))
        // The keys of plain objects are everywhere: `{ value: 1 }`.
        .filter(|decl| decl.listed || query.owner.is_some() && source.owner(decl) == query.owner)
        .map(|decl| {
            let owned = query.owner.is_some() && source.owner(decl) == query.owner;
            let kind = query.wants.is_none_or(|wanted| same_role(wanted, decl.kind));
            let fit = u8::from(owned) * 4 + u8::from(query.member == Some(decl.member)) * 2 + u8::from(kind);
            Candidate {
                location: source.location(decl),
                fit,
                order: (is_secondary(path), distance(path, query.from)),
            }
        })
        .collect()
}

/// In a Vue file only the part in `<style>` counts for a selector.
fn decl_is_style(kind: DefKind, lang: Lang) -> bool {
    kind == DefKind::Selector || family(lang) == Family::Css
}

fn same_role(wanted: DefKind, found: DefKind) -> bool {
    let callable = |kind| matches!(kind, DefKind::Function | DefKind::Method);
    wanted == found || callable(wanted) && callable(found)
}

/// Tests, builds and minified files come after the real sources.
fn is_secondary(path: &Path) -> bool {
    let folders = [
        "test",
        "tests",
        "__tests__",
        "spec",
        "dist",
        "build",
        "out",
        "fixtures",
        "examples",
        "public",
    ];
    let in_folder = path
        .components()
        .any(|part| folders.iter().any(|name| part.as_os_str() == *name));
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();

    in_folder
        || [".test.", ".spec.", "_test.", ".min.", "Test.php"]
            .iter()
            .any(|part| name.contains(part))
}

/// The count of folders to go up and down from one file to the other.
fn distance(path: &Path, from: &Path) -> usize {
    let shared = path
        .components()
        .zip(from.components())
        .take_while(|(a, b)| a == b)
        .count();
    path.components().count() + from.components().count() - 2 * shared
}
