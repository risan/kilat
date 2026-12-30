//! From the words of an import to a file.

use super::json::Json;
use crate::syntax::Lang;
use std::path::{Component, Path, PathBuf};

/// The languages that may import each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Web,
    Php,
    Go,
    Rust,
    Python,
    Css,
    Other,
}

pub fn family(lang: Lang) -> Family {
    match lang {
        Lang::JavaScript | Lang::Jsx | Lang::TypeScript | Lang::Tsx | Lang::Vue | Lang::Html => Family::Web,
        Lang::Php => Family::Php,
        Lang::Go => Family::Go,
        Lang::Rust => Family::Rust,
        Lang::Python => Family::Python,
        Lang::Css | Lang::Scss => Family::Css,
        _ => Family::Other,
    }
}

const WEB_EXTENSIONS: [&str; 11] = [
    "ts", "tsx", "d.ts", "js", "jsx", "vue", "mjs", "cjs", "mts", "cts", "json",
];

/// Maps of big PHP projects have some megabytes.
const MAX_CONFIG: u64 = 16 << 20;

/// So many files may a chain of `extends` lead through.
const MAX_CONFIGS: usize = 50;

/// Adds a path that comes from the text of a project. An absolute path, a drive or a network share
/// would replace the folder, and only to look for a file on a share already sends the name and
/// the password hash of the user to that server.
fn inside(folder: &Path, path: &str) -> Option<PathBuf> {
    let safe = !path.starts_with(['/', '\\']) && !path.contains(':');
    safe.then(|| folder.join(path))
}

/// Takes `.` and `..` out of a path without asking the disk.
pub fn normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();

    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            _ => result.push(part),
        }
    }

    result
}

/// The folders from the one of the file up to the root, or up to the disk when there is no root.
fn folders<'a>(root: Option<&'a Path>, file: &'a Path) -> impl Iterator<Item = &'a Path> {
    let inside = root.filter(|root| file.starts_with(root));

    file.ancestors()
        .skip(1)
        .take_while(move |folder| inside.is_none_or(|root| folder.starts_with(root)))
        .take(30)
}

fn read_text(path: &Path) -> Option<String> {
    let info = std::fs::metadata(path).ok()?;
    (info.is_file() && info.len() <= MAX_CONFIG)
        .then(|| std::fs::read_to_string(path).ok())
        .flatten()
}

fn read_json(path: &Path) -> Option<Json> {
    Json::parse(&read_text(path)?)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// The file that a module path without an extension stands for.
fn web_file(path: &Path) -> Option<PathBuf> {
    let path = normalize(path);

    if path.is_file() {
        return Some(path);
    }

    let guess = |base: &Path| {
        WEB_EXTENSIONS
            .iter()
            .map(|ext| with_suffix(base, &format!(".{ext}")))
            .find(|file| file.is_file())
    };

    // TypeScript sources import `./a.js` and mean `./a.ts`.
    let source = path
        .extension()
        .is_some_and(|ext| ext == "js" || ext == "jsx" || ext == "mjs");
    let stem = source.then(|| path.with_extension(""));

    guess(&path)
        .or_else(|| stem.and_then(|stem| guess(&stem)))
        .or_else(|| guess(&path.join("index")))
}

/// The file of a JavaScript module, in this project or in `node_modules`.
pub fn web_module(root: Option<&Path>, file: &Path, module: &str) -> Option<PathBuf> {
    // `./icon.svg?raw`
    let module = module
        .split(['?', '#'])
        .next()
        .filter(|module| !module.is_empty())
        .unwrap_or(module);
    let folder = file.parent()?;

    if module.starts_with('.') {
        return web_file(&inside(folder, module)?);
    }

    if let Some(path) = module.strip_prefix('/') {
        return [root?.to_owned(), root?.join("public")]
            .iter()
            .find_map(|folder| web_file(&inside(folder, path)?));
    }

    alias(root, file, module)
        .or_else(|| {
            let path = module.strip_prefix("@/").or_else(|| module.strip_prefix("~/"))?;
            folders(root, file).find_map(|folder| web_file(&inside(&folder.join("src"), path)?))
        })
        .or_else(|| package(root, file, module))
}

/// `paths` and `baseUrl` of the nearest tsconfig.json or jsconfig.json.
fn alias(root: Option<&Path>, file: &Path, module: &str) -> Option<PathBuf> {
    let mut seen = Vec::new();

    for folder in folders(root, file) {
        // Vite projects keep the paths in tsconfig.app.json.
        for name in ["tsconfig.json", "jsconfig.json", "tsconfig.app.json"] {
            if let Some(found) = config_alias(folder.join(name), module, &mut seen) {
                return Some(found);
            }
        }
    }

    None
}

fn config_alias(config: PathBuf, module: &str, seen: &mut Vec<PathBuf>) -> Option<PathBuf> {
    if seen.len() >= MAX_CONFIGS || seen.contains(&config) {
        return None;
    }

    let json = read_json(&config)?;
    seen.push(config.clone());
    let folder = config.parent()?;
    let options = json.get("compilerOptions");
    let base = options
        .and_then(|options| options.get("baseUrl"))
        .and_then(Json::as_str);
    let base_folder = inside(folder, base.unwrap_or("."))?;

    for (pattern, targets) in options
        .and_then(|options| options.get("paths"))
        .map_or(&[][..], Json::entries)
    {
        let (before, after) = pattern.split_once('*').unwrap_or((pattern, ""));

        let middle = if pattern.contains('*') {
            module
                .strip_prefix(before)
                .and_then(|rest| rest.strip_suffix(after))
        } else {
            (module == pattern).then_some("")
        };

        if let Some(middle) = middle {
            let found = targets
                .strings()
                .iter()
                .find_map(|target| web_file(&inside(&base_folder, &target.replacen('*', middle, 1))?));

            if found.is_some() {
                return found;
            }
        }
    }

    if base.is_some()
        && let Some(found) = inside(&base_folder, module).and_then(|path| web_file(&path))
    {
        return Some(found);
    }

    let parents = json.get("extends").map(Json::strings).unwrap_or_default();

    parents
        .into_iter()
        .filter(|parent| parent.starts_with('.'))
        .find_map(|parent| {
            let path = normalize(&inside(folder, parent)?);
            let path = if path.extension().is_some() {
                path
            } else {
                with_suffix(&path, ".json")
            };
            config_alias(path, module, seen)
        })
}

/// The name of the package and the path in it: `@vue/runtime-core/dist/x`.
fn split_package(module: &str) -> (&str, &str) {
    let parts = if module.starts_with('@') { 2 } else { 1 };
    let end = module
        .match_indices('/')
        .nth(parts - 1)
        .map_or(module.len(), |(at, _)| at);
    (&module[..end], module[end..].trim_start_matches('/'))
}

/// The folder of a package in the nearest `node_modules` that has it.
pub fn package_folder(root: Option<&Path>, file: &Path, module: &str) -> Option<PathBuf> {
    let (name, _) = split_package(module);

    if name.is_empty() || name.contains("..") {
        return None;
    }

    folders(root, file)
        .filter_map(|folder| inside(&folder.join("node_modules"), name))
        .find(|folder| folder.is_dir())
}

/// The types of a package, or else its code.
fn package(root: Option<&Path>, file: &Path, module: &str) -> Option<PathBuf> {
    let (name, inner) = split_package(module);
    let types = format!("@types/{}", name.trim_start_matches('@').replace('/', "__"));
    let own = package_folder(root, file, name);
    let typed = package_folder(root, file, &types);

    if !inner.is_empty() {
        return [&own, &typed].into_iter().flatten().find_map(|folder| {
            let entry = read_json(&folder.join("package.json"))
                .and_then(|json| export_entry(json.get("exports")?.get(&format!("./{inner}"))?, 0));
            entry
                .and_then(|entry| types_file(&inside(folder, &entry)?))
                .or_else(|| types_file(&inside(folder, inner)?))
        });
    }

    let own_entry = own.as_deref().and_then(package_entry);

    match own_entry {
        Some(entry) if is_types(&entry) => Some(entry),
        other => typed.as_deref().and_then(package_entry).or(other),
    }
}

fn is_types(path: &Path) -> bool {
    path.to_str()
        .is_some_and(|path| path.ends_with(".d.ts") || path.ends_with(".d.mts") || path.ends_with(".d.cts"))
}

/// `dist/index.js` often has `dist/index.d.ts` next to it.
fn types_file(path: &Path) -> Option<PathBuf> {
    let types = path.with_extension("d.ts");
    if types.is_file() {
        Some(normalize(&types))
    } else {
        web_file(path)
    }
}

fn package_entry(folder: &Path) -> Option<PathBuf> {
    let json = read_json(&folder.join("package.json"))?;
    let types = ["types", "typings"]
        .iter()
        .find_map(|key| json.get(key))
        .and_then(Json::as_str);
    let exports = json
        .get("exports")
        .and_then(|exports| export_entry(exports.get(".").unwrap_or(exports), 0));
    let main = ["module", "main"]
        .iter()
        .find_map(|key| json.get(key))
        .and_then(Json::as_str);

    [
        types.map(str::to_owned),
        exports,
        main.map(str::to_owned),
        Some("index".to_owned()),
    ]
    .into_iter()
    .flatten()
    .find_map(|entry| types_file(&inside(folder, &entry)?))
}

/// The best target in the conditions of an `exports` entry: types before code.
fn export_entry(json: &Json, depth: usize) -> Option<String> {
    if let Some(path) = json.as_str() {
        return Some(path.to_owned());
    }

    if depth > 5 {
        return None;
    }

    ["types", "import", "module", "default", "require", "node"]
        .iter()
        .filter_map(|condition| json.get(condition))
        .find_map(|entry| export_entry(entry, depth + 1))
}

/// The files that may hold a PHP class: by PSR-4 of the project, then of the installed packages.
pub fn php_class(root: Option<&Path>, file: &Path, class: &str) -> Option<PathBuf> {
    let class = class.trim_start_matches('\\');

    folders(root, file)
        .filter(|folder| folder.join("composer.json").is_file())
        .find_map(|folder| {
            let json = read_json(&folder.join("composer.json"));
            let sections = ["autoload", "autoload-dev"];
            let mut rules: Vec<(String, PathBuf)> = Vec::new();

            for section in sections
                .iter()
                .filter_map(|section| json.as_ref()?.get(section)?.get("psr-4"))
            {
                for (prefix, paths) in section.entries() {
                    rules.extend(
                        paths
                            .strings()
                            .into_iter()
                            .filter_map(|path| Some((prefix.clone(), inside(folder, path)?))),
                    );
                }
            }

            psr4(&mut rules, class).or_else(|| installed_class(folder, class))
        })
}

/// The longest prefix wins.
fn psr4(rules: &mut [(String, PathBuf)], class: &str) -> Option<PathBuf> {
    rules.sort_by_key(|(prefix, _)| std::cmp::Reverse(prefix.len()));

    rules.iter().find_map(|(prefix, folder)| {
        let rest = class.strip_prefix(prefix.as_str())?;
        let path = normalize(&inside(folder, &format!("{}.php", rest.replace('\\', "/")))?);
        path.is_file().then_some(path)
    })
}

/// Reads the maps that Composer writes: `'Name\\' => array($vendorDir . '/a/src'),`.
fn installed_class(folder: &Path, class: &str) -> Option<PathBuf> {
    let vendor = folder.join("vendor");
    let base = |line: &str| {
        if line.contains("$baseDir") {
            folder.to_owned()
        } else {
            vendor.clone()
        }
    };
    let quoted = |text: &str| -> Vec<String> {
        text.split('\'')
            .skip(1)
            .step_by(2)
            .map(|part| part.replace("\\\\", "\\"))
            .collect()
    };

    let mut rules = Vec::new();
    let map = read_text(&vendor.join("composer/autoload_psr4.php")).unwrap_or_default();

    for line in map.lines() {
        let Some((prefix, paths)) = line.split_once("=>") else {
            continue;
        };
        let Some(prefix) = quoted(prefix)
            .into_iter()
            .next()
            .filter(|prefix| class.starts_with(prefix.as_str()))
        else {
            continue;
        };

        for path in quoted(paths) {
            rules
                .extend(inside(&base(line), path.trim_start_matches('/')).map(|path| (prefix.clone(), path)));
        }
    }

    if let Some(path) = psr4(&mut rules, class) {
        return Some(path);
    }

    let map = read_text(&vendor.join("composer/autoload_classmap.php"))?;
    let key = format!("'{}' =>", class.replace('\\', "\\\\"));
    let line = map.lines().find(|line| line.trim_start().starts_with(&key))?;
    let path = quoted(line).pop()?;
    let path = inside(&base(line), path.trim_start_matches('/'))?;
    path.is_file().then_some(path)
}

/// The file of a Python module such as `a.b` or `..b`.
pub fn python_module(root: Option<&Path>, file: &Path, module: &str) -> Option<PathBuf> {
    let name = module.trim_start_matches('.');
    let dots = module.len() - name.len();
    let path: PathBuf = name.split('.').filter(|part| !part.is_empty()).collect();

    let guess = |folder: &Path| {
        let path = folder.join(&path);
        let candidates = [
            path.with_extension("py"),
            path.join("__init__.py"),
            path.with_extension("pyi"),
            path.join("__init__.pyi"),
        ];
        candidates.into_iter().find(|path| path.is_file())
    };

    if dots > 0 {
        return guess(file.ancestors().nth(dots)?);
    }

    folders(root, file)
        .find_map(|folder| guess(folder).or_else(|| guess(&folder.join("src"))))
        .or_else(|| folders(root, file).find_map(|folder| guess(&site_packages(folder)?)))
}

/// `.venv/lib/python3.12/site-packages`, or `.venv/Lib/site-packages` on Windows.
pub fn site_packages(folder: &Path) -> Option<PathBuf> {
    [".venv", "venv"]
        .iter()
        .map(|name| folder.join(name))
        .find_map(|venv| {
            let windows = venv.join("Lib/site-packages");

            if windows.is_dir() {
                return Some(windows);
            }

            let versions = std::fs::read_dir(venv.join("lib")).ok()?;
            versions
                .flatten()
                .map(|entry| entry.path().join("site-packages"))
                .find(|path| path.is_dir())
        })
}

/// The folder of a Go package in the module of this file.
pub fn go_package(root: Option<&Path>, file: &Path, module: &str) -> Option<PathBuf> {
    folders(root, file).find_map(|folder| {
        let text = read_text(&folder.join("go.mod"))?;
        let name = text
            .lines()
            .find_map(|line| line.trim().strip_prefix("module "))?
            .trim()
            .trim_matches('"');
        let rest = module.strip_prefix(name)?;

        if !rest.is_empty() && !rest.starts_with('/') {
            return None;
        }

        let path = inside(folder, rest.trim_start_matches('/'))?;
        path.is_dir().then_some(path)
    })
}

/// Where a Rust path leads: the file of its module, and what is left of the path in there.
pub fn rust_path(root: Option<&Path>, file: &Path, path: &str) -> Option<(PathBuf, Vec<String>)> {
    let parts: Vec<&str> = path.split("::").filter(|part| !part.is_empty()).collect();
    let (first, rest) = parts.split_first()?;
    let source = folders(root, file)
        .find(|folder| folder.join("Cargo.toml").is_file())?
        .join("src");
    let entry = |folder: &Path| {
        ["lib.rs", "main.rs"]
            .iter()
            .map(|name| folder.join(name))
            .find(|path| path.is_file())
    };
    let mut rest = rest;

    let mut current = match *first {
        "crate" => rust_root(&source, file)?,
        "self" => file.to_owned(),
        "super" => {
            let mut current = rust_parent(file)?;

            while rest.first() == Some(&"super") {
                current = rust_parent(&current)?;
                rest = &rest[1..];
            }

            current
        }
        name => {
            // Another crate of the workspace, or a module next to this file.
            let folder = root.and_then(|root| rust_crate(root, &source, name));

            match folder {
                Some(folder) => entry(&folder)?,
                None => {
                    rest = &parts;
                    file.to_owned()
                }
            }
        }
    };

    while let Some((part, after)) = rest.split_first() {
        let Some(next) = rust_child(&current, part) else {
            break;
        };
        current = next;
        rest = after;
    }

    Some((current, rest.iter().map(|part| (*part).to_owned()).collect()))
}

/// The file that `crate` means: a package may have a library and several programs.
fn rust_root(source: &Path, file: &Path) -> Option<PathBuf> {
    if is_rust_program(file) {
        return Some(file.to_owned());
    }

    // `src/bin/tool/main.rs` and `tests/suite/main.rs`
    let package = source.parent()?;
    let folders = file.ancestors().skip(1);
    let own = folders
        .take_while(|folder| *folder != source && *folder != package)
        .map(|folder| folder.join("main.rs"))
        .find(|path| path.is_file());

    if own.is_some() {
        return own;
    }

    let [library, program] = ["lib.rs", "main.rs"].map(|name| source.join(name));

    if !library.is_file() || !program.is_file() {
        return [library, program].into_iter().find(|path| path.is_file());
    }

    if file == library || file == program {
        return Some(file.to_owned());
    }

    // The one that has the module with this file.
    let top = file.strip_prefix(source).ok()?.components().next()?;
    let module = format!("mod {};", Path::new(&top).file_stem()?.to_str()?);
    let has_module = |path: &Path| read_text(path).is_some_and(|text| text.contains(&module));
    let use_program = has_module(&program) && !has_module(&library);
    Some(if use_program { program } else { library })
}

/// Whether the file is a program or a test of its own: `src/bin/tool.rs` or `tests/store.rs`.
fn is_rust_program(file: &Path) -> bool {
    let Some(folder) = file.parent() else {
        return false;
    };
    let named = |name: &str| folder.file_name().is_some_and(|folder| folder == name);

    let package = if folder.ends_with("src/bin") {
        folder.ancestors().nth(2)
    } else if named("tests") || named("examples") || named("benches") {
        folder.parent()
    } else {
        None
    };
    package.is_some_and(|package| package.join("Cargo.toml").is_file())
}

/// Whether the modules of this file are next to it, not in a folder with its name.
fn is_rust_entry(file: &Path) -> bool {
    file.file_name()
        .is_some_and(|name| name == "mod.rs" || name == "lib.rs" || name == "main.rs")
        || is_rust_program(file)
}

/// The file of `mod name;` in this file.
fn rust_child(file: &Path, name: &str) -> Option<PathBuf> {
    let folder = if is_rust_entry(file) {
        file.parent()?.to_owned()
    } else {
        file.with_extension("")
    };

    [
        folder.join(format!("{name}.rs")),
        folder.join(name).join("mod.rs"),
    ]
    .into_iter()
    .find(|path| path.is_file())
}

/// The file that says `mod` for this one.
fn rust_parent(file: &Path) -> Option<PathBuf> {
    if is_rust_program(file) {
        return None;
    }

    let folder = file.parent()?;
    let folder = if is_rust_entry(file) {
        folder.parent()?
    } else {
        folder
    };
    let is_file = |path: &PathBuf| path.is_file();

    Some(folder.join("mod.rs"))
        .filter(is_file)
        .or_else(|| rust_root(folder, file))
        .or_else(|| Some(folder.with_extension("rs")).filter(is_file))
}

/// The `src` folder of a crate with this name: the own one, or one near in the workspace.
fn rust_crate(root: &Path, own: &Path, name: &str) -> Option<PathBuf> {
    let named = |folder: &Path| {
        let text = read_text(&folder.join("Cargo.toml"))?;
        let line = text
            .lines()
            .filter(|line| line.trim_start().starts_with("name"))
            .any(|line| {
                line.split('"')
                    .nth(1)
                    .is_some_and(|found| found.replace('-', "_") == name)
            });
        line.then(|| folder.join("src"))
    };

    if let Some(found) = own.parent().and_then(named) {
        return Some(found);
    }

    let dashed = name.replace('_', "-");
    let folders = [
        root.to_owned(),
        root.join("crates"),
        root.join("packages"),
        root.join("libs"),
    ];

    folders
        .iter()
        .flat_map(|folder| [folder.join(name), folder.join(&dashed)])
        .find_map(|folder| named(&folder))
}

/// The file behind a path in a string: a link, a `src`, an `@import` or an `include`.
pub fn linked_file(root: Option<&Path>, file: &Path, lang: Lang, link: &str) -> Option<PathBuf> {
    let link = link.trim();
    let scheme = link.contains("://") || link.starts_with("mailto:") || link.starts_with("data:");

    if link.is_empty() || scheme || link.len() > 1000 || link.contains(['\n', '\0']) {
        return None;
    }

    let path = link.split(['?', '#']).next().filter(|path| !path.is_empty())?;
    let path = path.replace("%20", " ");
    let folder = file.parent()?;
    let is_file = |path: PathBuf| Some(normalize(&path)).filter(|path| path.is_file());

    let below = |folder: &Path| is_file(inside(folder, path.trim_start_matches('/'))?);
    let near = below(folder).or_else(|| below(root?));

    if near.is_some() {
        return near;
    }

    match family(lang) {
        // Bare names in strings are only modules when they look like a path or a package.
        Family::Web => web_module(root, file, link),
        Family::Css => {
            let path = inside(folder, path.trim_start_matches('~'))?;
            let name = path.file_name()?.to_str()?.to_owned();

            ["scss", "css", "less"].iter().find_map(|ext| {
                is_file(with_suffix(&path, &format!(".{ext}")))
                    .or_else(|| is_file(path.with_file_name(format!("_{name}.{ext}"))))
            })
        }
        Family::Go => first_go_file(&go_package(root, file, link)?),
        _ => None,
    }
}

/// The file named like the package, or its first one that is not a test.
pub fn first_go_file(folder: &Path) -> Option<PathBuf> {
    let files = go_files(folder);
    let name = folder.file_name()?.to_str()?;
    files
        .iter()
        .find(|file| file.file_stem().is_some_and(|stem| stem == name))
        .or(files.first())
        .cloned()
}

/// The files of a Go package without its tests, in order.
pub fn go_files(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.to_str()
                .is_some_and(|path| path.ends_with(".go") && !path.ends_with("_test.go"))
        })
        .collect();
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Path` knows the forms of Windows only on Windows, so this does not ask it.
    #[test]
    fn a_project_cannot_name_a_drive_or_a_share() {
        let folder = Path::new("project");

        for path in [
            "/etc/x",
            "//server/share",
            r"\\server\share",
            r"\x",
            r"\\?\C:\x",
            "C:/x",
            "c:x",
            "./C:/x",
        ] {
            assert_eq!(inside(folder, path), None, "{path}");
        }

        assert_eq!(inside(folder, "../shared/x"), Some(folder.join("../shared/x")));
    }
}
