use kilat_core::definition::{DefKind, find, outline, word_at};
use kilat_core::syntax::Lang;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// Counts what each thread asks for, to see that a lookup does not copy a text again and again.
struct Counting;

thread_local! {
    static ALLOCATED: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATED.with(|bytes| bytes.set(bytes.get() + layout.size()));
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn project(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/code")
        .join(name)
}

/// Finds from the `|` in `place`, which is a piece of the file; gives `path:line` for each result.
fn find_from(root: &str, file: &str, place: &str) -> Vec<String> {
    let root = project(root);
    let path = root.join(file);
    let text = std::fs::read_to_string(&path).unwrap();
    let cursor = place.find('|').expect("a cursor in the place");
    let at = text
        .find(&place.replacen('|', "", 1))
        .unwrap_or_else(|| panic!("{place} is not in {file}"));
    let lang = Lang::detect(&path, text.lines().next().unwrap_or_default());
    let found = find(
        Some(&root),
        &path,
        lang,
        &text,
        at + cursor,
        &AtomicBool::new(false),
    );

    found
        .iter()
        .map(|location| {
            let target = std::fs::read_to_string(&location.path).unwrap();
            let line = target.lines().nth(location.line).unwrap_or_default();
            assert!(line.is_char_boundary(location.column), "{location:?}");
            assert_eq!(location.preview, line.trim());

            let path = location
                .path
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            format!("{path}:{}", location.line + 1)
        })
        .collect()
}

#[track_caller]
fn check(root: &str, file: &str, cases: &[(&str, &[&str])]) {
    let wrong: Vec<_> = cases
        .iter()
        .map(|(place, expected)| (place, expected, find_from(root, file, place)))
        .filter(|(_, expected, found)| found != *expected)
        .map(|(place, expected, found)| format!("{place}\n  expected {expected:?}\n  found    {found:?}"))
        .collect();

    assert!(wrong.is_empty(), "{file}\n{}", wrong.join("\n"));
}

/// Writes a project for one test. `check` takes its path like the name of a fixture.
fn write_project(name: &str, files: &[(&str, &str)]) -> String {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);

    for (file, text) in files {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    root.to_str().unwrap().to_owned()
}

#[test]
fn columns_are_those_of_the_editor() {
    let root = write_project("encodings", &[]);
    let root = Path::new(&root);
    std::fs::create_dir_all(root).unwrap();
    let line = "/* \u{e9} */ export function target() {}";
    let wide: Vec<u8> = line.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let files = [
        [&[0xef, 0xbb, 0xbf], line.as_bytes()].concat(),
        line.chars().map(|c| c as u8).collect(),
        [&[0xff, 0xfe][..], &wide].concat(),
    ];

    for (number, bytes) in files.iter().enumerate() {
        std::fs::write(root.join("file.ts"), bytes).unwrap();
        let text = "target()";
        let from = root.join("new.ts");
        let found = find(
            Some(root),
            &from,
            Lang::TypeScript,
            text,
            0,
            &AtomicBool::new(false),
        );
        assert_eq!(found.len(), 1, "file {number}");
        assert_eq!(Some(found[0].column), line.find("target"), "file {number}");
    }
}

/// The files that the lookup at the `|` in `place` gives.
fn targets(root: &Path, file: &str, place: &str) -> Vec<PathBuf> {
    let path = root.join(file);
    let text = std::fs::read_to_string(&path).unwrap();
    let at = text
        .find(&place.replacen('|', "", 1))
        .unwrap_or_else(|| panic!("{place} is not in {file}"));
    let at = at + place.find('|').expect("a cursor in the place");
    let cancel = AtomicBool::new(false);
    let found = find(Some(root), &path, Lang::detect(&path, ""), &text, at, &cancel);
    found.into_iter().map(|location| location.path).collect()
}

/// The cases that lead out of the root, also through a link.
fn escapes<'a>(root: &Path, cases: &[(&'a str, &str)]) -> Vec<(&'a str, Vec<PathBuf>)> {
    let real = std::fs::canonicalize(root).unwrap();
    let outside = |path: &PathBuf| !std::fs::canonicalize(path).unwrap().starts_with(&real);
    cases
        .iter()
        .map(|(file, place)| (*file, targets(root, file, place)))
        .filter(|(_, found)| found.iter().any(outside))
        .collect()
}

#[test]
fn never_leaves_the_project() {
    let walls = write_project(
        "walls",
        &[
            ("outside/far.ts", "export const far = 1;"),
            ("outside/far.d.ts", "export const far: number;"),
            ("outside/Far.php", "<?php\nnamespace Far;\nclass Far {}"),
            ("outside/far.go", "package outside\nfunc Far() {}"),
            ("outside/far.py", "def far():\n    pass\n"),
            ("outside/far.md", "# Far"),
            ("outside/far.scss", "$far: 1;"),
            (
                "outside/config.json",
                r#"{ "compilerOptions": { "paths": { "far": ["./far"] } } }"#,
            ),
            ("mod.rs", "pub fn far() {}"),
        ],
    );
    let walls = Path::new(&walls);
    let outside = walls.join("outside").to_str().unwrap().replace('\\', "/");
    let alias =
        |target: &str| format!(r#"{{ "compilerOptions": {{ "paths": {{ "far": ["{target}"] }} }} }}"#);
    let based = |base: &str| format!(r#"{{ "compilerOptions": {{ "baseUrl": "{base}" }} }}"#);
    let composer = |path: &str| format!(r#"{{ "autoload": {{ "psr-4": {{ "Far\\\\": "{path}" }} }} }}"#);
    let import = "import { far } from \"far\";";
    let absolute = format!("import {{ far }} from \"/{outside}/far\";");
    let root = write_project(
        "walls/inside",
        &[
            ("absolute.ts", absolute.as_str()),
            ("absolute/tsconfig.json", &alias(&format!("{outside}/far"))),
            ("absolute/main.ts", import),
            ("absolute-base/tsconfig.json", &based(&outside)),
            ("absolute-base/main.ts", import),
            ("absolute-composer/composer.json", &composer(&outside)),
            ("absolute-composer/main.php", "<?php\nuse Far\\Far;"),
            ("relative.ts", "import { far } from \"../outside/far\";"),
            ("alias/tsconfig.json", &alias("../../outside/far")),
            ("alias/main.ts", import),
            ("base/tsconfig.json", &based("../../outside")),
            ("base/main.ts", import),
            (
                "extends/tsconfig.json",
                r#"{ "extends": "../../outside/config" }"#,
            ),
            ("extends/main.ts", import),
            (
                "pkg/node_modules/dep/package.json",
                r#"{ "types": "../../../../outside/far.d.ts" }"#,
            ),
            ("pkg/main.ts", "import { far } from \"dep\";"),
            ("composer/composer.json", &composer("../../outside")),
            ("composer/main.php", "<?php\nuse Far\\Far;"),
            ("maps/composer.json", "{}"),
            (
                "maps/vendor/composer/autoload_psr4.php",
                "<?php return array(\n'Far\\\\' => array($baseDir . '/../../outside'),\n);",
            ),
            ("maps/main.php", "<?php\nuse Far\\Far;"),
            ("go.mod", "module app"),
            ("main.go", "package main\nimport \"app/../outside\"\n"),
            ("py/main.py", "from ...outside.far import far\n"),
            ("Cargo.toml", "[package]"),
            ("mod.rs", "use super::far;"),
            ("readme.md", "[far](../outside/far.md)"),
            ("style.scss", "@import \"../outside/far\";"),
        ],
    );
    let found = escapes(
        Path::new(&root),
        &[
            ("absolute.ts", "{ |far"),
            ("absolute/main.ts", "{ |far"),
            ("absolute-base/main.ts", "{ |far"),
            ("absolute-composer/main.php", "Far\\|Far"),
            ("relative.ts", "{ |far"),
            ("alias/main.ts", "{ |far"),
            ("base/main.ts", "{ |far"),
            ("extends/main.ts", "{ |far"),
            ("pkg/main.ts", "{ |far"),
            ("composer/main.php", "Far\\|Far"),
            ("maps/main.php", "Far\\|Far"),
            ("main.go", "\"app/|.."),
            ("py/main.py", "import |far"),
            ("mod.rs", "super::|far"),
            ("readme.md", "[|far]"),
            ("style.scss", "\"../|outside"),
        ],
    );
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn imports_within_the_root_still_work() {
    let root = write_project(
        "siblings",
        &[
            (
                "app/main.ts",
                "import { near } from \"../shared/near\";\nimport { far } from \"far\";",
            ),
            (
                "app/tsconfig.json",
                r#"{ "extends": "../base.json", "compilerOptions": {} }"#,
            ),
            (
                "base.json",
                r#"{ "compilerOptions": { "baseUrl": ".", "paths": { "far": ["shared/far"] } } }"#,
            ),
            ("shared/near.ts", "export const near = 1;"),
            ("shared/far.ts", "export const far = 1;"),
        ],
    );
    let root = Path::new(&root);
    assert_eq!(
        targets(root, "app/main.ts", "{ |near"),
        [root.join("shared/near.ts")]
    );
    assert_eq!(
        targets(root, "app/main.ts", "{ |far"),
        [root.join("shared/far.ts")]
    );
}

/// Without an open folder the nearest manifest says where the project ends.
#[test]
fn a_file_outside_any_folder_stays_in_its_package() {
    let folder = write_project(
        "loose",
        &[
            ("pkg/package.json", "{}"),
            (
                "pkg/src/deep/a.ts",
                "import { near } from \"../util\";\nimport { far } from \"../../../far\";",
            ),
            ("pkg/src/util.ts", "export const near = 1;"),
            ("far.ts", "export const far = 1;"),
        ],
    );
    let path = Path::new(&folder).join("pkg/src/deep/a.ts");
    let text = std::fs::read_to_string(&path).unwrap();
    let at = |word: &str| {
        let cancel = AtomicBool::new(false);
        let offset = text.find(word).unwrap();
        let found = find(None, &path, Lang::TypeScript, &text, offset, &cancel);
        found[0].path.file_name().unwrap().to_str().unwrap().to_owned()
    };
    assert_eq!(at("near"), "util.ts");
    assert_eq!(at("far }"), "a.ts");
}

#[cfg(unix)]
#[test]
fn links_are_followed_only_within_the_root() {
    let walls = write_project(
        "links",
        &[
            ("outside/far.ts", "export const far = 1;"),
            ("outside/far.go", "package store\nfunc Far() {}"),
            ("outside/index.d.ts", "export const far: number;"),
            ("outside/Card.vue", "<p></p>"),
            ("inside/card.vue", "<template><Card /></template>"),
            ("inside/lib/index.ts", "export const lib = 1;"),
            (
                "inside/node_modules/.pnpm/dep@1/node_modules/dep/index.d.ts",
                "export const dep: number;",
            ),
            ("inside/web/main.ts", "import { lib } from \"@own/lib\";"),
            (
                "inside/pnpm.ts",
                "import { dep } from \"dep\";\nimport { far } from \"evil\";",
            ),
            ("inside/folder.ts", "import { far } from \"./linked/far\";"),
            ("inside/file.ts", "import { far } from \"./far_link\";"),
            ("inside/go.mod", "module app"),
            (
                "inside/main.go",
                "package main\nimport \"app/store\"\nfunc main() { store.Far() }\n",
            ),
            ("inside/store/store.go", "package store\nfunc Near() {}"),
        ],
    );
    let root = Path::new(&walls).join("inside");
    let link = |target: &str, name: &str| {
        let name = root.join(name);
        std::fs::create_dir_all(name.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target, name).unwrap();
    };
    link("../outside", "linked");
    link("../outside/far.ts", "far_link.ts");
    link("../../outside/Card.vue", "parts/Card.vue");
    link("../../outside/far.go", "store/far.go");
    link("../../outside", "node_modules/evil");
    link(".pnpm/dep@1/node_modules/dep", "node_modules/dep");
    link("../../../lib", "web/node_modules/@own/lib");

    let found = escapes(
        &root,
        &[
            ("folder.ts", "{ |far"),
            ("file.ts", "{ |far"),
            ("pnpm.ts", "{ |far"),
            ("main.go", "store.|Far"),
            ("card.vue", "<|Card"),
        ],
    );
    assert!(found.is_empty(), "{found:#?}");
    assert_eq!(
        targets(&root, "pnpm.ts", "{ |dep"),
        [root.join("node_modules/dep/index.d.ts")]
    );
    assert_eq!(
        targets(&root, "web/main.ts", "{ |lib"),
        [root.join("web/node_modules/@own/lib/index.ts")]
    );

    // A folder that is opened through a link is the project like any other.
    let alias = Path::new(&walls).join("alias");
    std::os::unix::fs::symlink("inside", &alias).unwrap();
    assert_eq!(
        targets(&alias, "pnpm.ts", "{ |dep"),
        [alias.join("node_modules/dep/index.d.ts")]
    );
}

#[test]
fn a_long_prefix_is_not_copied_for_each_path() {
    // A copy for each of the paths would be 128 MB.
    let prefix = "A".repeat(32 << 10);
    let paths = vec!["'a/'"; 4000].join(",");
    let composer = format!(
        r#"{{ "autoload": {{ "psr-4": {{ "{prefix}\\": [{}] }} }} }}"#,
        paths.replace('\'', "\"")
    );
    let map = format!("<?php return array(\n'{prefix}\\\\' => array({paths}),\n);");
    let main = format!("<?php\nuse {prefix}\\Far;\n");

    let own = [("composer.json", composer.as_str()), ("main.php", main.as_str())];
    let installed = [
        ("composer.json", "{}"),
        ("vendor/composer/autoload_psr4.php", map.as_str()),
        ("main.php", main.as_str()),
    ];

    for (name, files) in [("prefix-own", &own[..]), ("prefix-installed", &installed[..])] {
        let root = write_project(name, files);
        let before = ALLOCATED.get();
        targets(Path::new(&root), "main.php", "\\|Far");
        let asked = ALLOCATED.get() - before;
        assert!(asked < 64 << 20, "{name} asked for {} MB", asked >> 20);
    }
}

#[test]
fn files_that_are_missing_count_as_work() {
    let missing: Vec<String> = (0..20_000).map(|number| format!("\"./no{number}\"")).collect();
    let config = format!(r#"{{ "extends": [{}, "./real"] }}"#, missing.join(","));
    let root = write_project(
        "missing",
        &[
            ("tsconfig.json", config.as_str()),
            (
                "real.json",
                r#"{ "compilerOptions": { "paths": { "far": ["./far"] } } }"#,
            ),
            ("far.ts", "export const far = 1;"),
            ("main.ts", "import { far } from \"far\";"),
        ],
    );
    let found = targets(Path::new(&root), "main.ts", "{ |far");
    assert!(!found.contains(&Path::new(&root).join("far.ts")), "{found:?}");
}

#[test]
fn a_list_of_candidates_has_an_end() {
    let files: Vec<String> = (0..60).map(|number| format!("p{number}/Card.vue")).collect();
    let mut files: Vec<(&str, &str)> = files.iter().map(|file| (file.as_str(), "<p></p>")).collect();
    let script = format!("class A {{\n{}}}\nother.same();\n", "same() {}\n".repeat(100));
    files.push(("main.vue", "<template><Card /></template>"));
    files.push(("main.ts", &script));
    let root = write_project("candidates", &files);
    let root = Path::new(&root);
    assert_eq!(targets(root, "main.vue", "<|Card").len(), 50);
    assert_eq!(targets(root, "main.ts", "other.|same").len(), 50);
}

/// Windows lets anyone make a junction, the link to a folder.
#[cfg(windows)]
#[test]
fn junctions_are_followed_only_within_the_root() {
    let walls = write_project(
        "junctions",
        &[
            ("outside/far.ts", "export const far = 1;"),
            ("inside/lib/near.ts", "export const near = 1;"),
            (
                "inside/main.ts",
                "import { far } from \"./out/far\";\nimport { near } from \"./in/near\";",
            ),
        ],
    );
    let walls = Path::new(&walls);

    for (name, target) in [("out", "outside"), ("in", "lib")] {
        let target = match name {
            "in" => walls.join("inside").join(target),
            _ => walls.join(target),
        };
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([walls.join("inside").join(name), target])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }

    let root = walls.join("inside");
    assert!(escapes(&root, &[("main.ts", "{ |far")]).is_empty());
    assert_eq!(targets(&root, "main.ts", "{ |near"), [root.join("in/near.ts")]);
}

/// Stops the lookup after some seconds, so that a wrong one fails and does not hang.
#[track_caller]
fn check_fast(root: &str, file: &str, place: &str) -> usize {
    let root = Path::new(root);
    let path = root.join(file);
    let text = std::fs::read_to_string(&path).unwrap();
    let cancel = std::sync::Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(4));
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    let start = std::time::Instant::now();
    let found = find(
        Some(root),
        &path,
        Lang::detect(&path, ""),
        &text,
        text.find(place).unwrap(),
        &cancel,
    );
    assert!(start.elapsed().as_secs() < 3, "{file} took {:?}", start.elapsed());
    found.len()
}

#[test]
fn circles_of_files_end() {
    let names: Vec<String> = (0..15).map(|number| format!("a{number}")).collect();
    let reexports: String = names
        .iter()
        .map(|name| format!("export * from \"./{name}\";\n"))
        .collect();
    let parents: Vec<String> = names.iter().map(|name| format!("\"./{name}.json\"")).collect();
    let config = format!(r#"{{ "extends": [{}] }}"#, parents.join(", "));
    let types: Vec<String> = (0..15).map(|number| format!("Type{number}")).collect();
    let mut classes: String = types
        .iter()
        .map(|name| format!("class {name}({}):\n    pass\n", types.join(", ")))
        .collect();
    classes.push_str("Type1.missing()\n");
    let mut files = vec![
        (
            "main.ts".to_owned(),
            "import { missing } from \"./a0\";".to_owned(),
        ),
        (
            "config/main.ts".to_owned(),
            "import { missing } from \"nowhere\";".to_owned(),
        ),
        ("config/tsconfig.json".to_owned(), config.clone()),
        ("classes.py".to_owned(), classes),
    ];

    for name in &names {
        files.push((format!("{name}.ts"), reexports.clone()));
        files.push((format!("config/{name}.json"), config.clone()));
    }

    let files: Vec<(&str, &str)> = files.iter().map(|(name, text)| (&**name, &**text)).collect();
    let root = write_project("circles", &files);
    check_fast(&root, "main.ts", "missing");
    check_fast(&root, "config/main.ts", "missing");
    check_fast(&root, "classes.py", "missing");
}

#[test]
fn many_definitions_on_one_line_are_fast() {
    let root = write_project(
        "generated",
        &[("big.ts", &"var twin=1;".repeat(150_000)), ("main.ts", "twin()")],
    );
    assert_eq!(check_fast(&root, "main.ts", "twin"), 50);
}

#[test]
fn names_end_with_their_scope() {
    let root = write_project(
        "scopes",
        &[
            (
                "local.py",
                "def f():\n    value = 1\nvalue = value\nprint(value)\ndef g():\n    other = 1\nother()\n",
            ),
            (
                "expressions.ts",
                "const a = function inner() { inner(1); };\ninner(2);\nreturn new (class Hidden { x = Hidden; });\n\
                 Hidden;\nfunction over(): void\nfunction next() {}\nnext();\n",
            ),
            (
                "others.ts",
                "export function inner() {}\nexport class Hidden {}\n",
            ),
            (
                "List.vue",
                "<script setup>\nconst item = 1;\nconst row = 2;\n</script>\n<template>\n\
                 <li :key=\"item.id\" v-for=\"item in 3\"><br>{{ item }}</li>\n<p>{{ item + 1 }}</p>\n\
                 <Table #cell=\"{ row }\" @click=\"() => row > 1\"/>\n<p>{{ row + 1 }}</p>\n\
                 <img v-for=\"row in 3\"><p>{{ row + 2 }}</p>\n</template>\n",
            ),
            ("index.ts", "const helper = 1;\nexport * from \"./real\";\n"),
            ("real.ts", "const unused = 1;\nexport const helper = 2;\n"),
            ("alone.ts", "const helper = 1;\n"),
            (
                "main.ts",
                "import { helper } from \"./index\";\nimport { helper as h } from \"./alone\";\n",
            ),
        ],
    );
    check(&root, "local.py", &[("\n|other()", &[])]);
    check(
        &root,
        "expressions.ts",
        &[
            ("in|ner(1)", &["expressions.ts:1"]),
            ("in|ner(2)", &["others.ts:1"]),
            ("x = Hid|den", &["expressions.ts:3"]),
            ("Hid|den;\nfunction", &["others.ts:2"]),
            ("ne|xt();", &["expressions.ts:6"]),
        ],
    );
    check(
        &root,
        "List.vue",
        &[
            ("\"it|em.id", &["List.vue:6"]),
            ("{{ it|em }}", &["List.vue:6"]),
            ("{{ it|em + 1", &["List.vue:2"]),
            ("() => ro|w", &["List.vue:8"]),
            ("{{ ro|w + 1", &["List.vue:3"]),
            ("{{ ro|w + 2", &["List.vue:3"]),
        ],
    );
    check(
        &root,
        "main.ts",
        &[
            ("{ hel|per }", &["real.ts:2"]),
            // Better the private name than nothing.
            ("helper as |h", &["alone.ts:1"]),
        ],
    );
}

#[test]
fn finds_declarations_in_every_form() {
    let root = write_project(
        "forms",
        &[
            ("Cargo.toml", "[package]\nname = \"forms\"\n"),
            ("src/lib.rs", "pub mod shared;\npub struct Config;\n"),
            (
                "src/main.rs",
                "mod only;\nstruct Config;\nfn main() { let c: crate::Config; }\n",
            ),
            ("src/shared.rs", "fn f() -> crate::Config {}\n"),
            (
                "src/only.rs",
                "fn f() -> crate::Config {}\nfn g() -> super::Config {}\n",
            ),
            (
                "src/bin/tool.rs",
                "mod part;\nstruct Config;\nfn main() { let c: crate::Config; }\n",
            ),
            ("src/bin/part.rs", ""),
            ("tests/all.rs", "struct Config;\nfn f() -> crate::Config {}\n"),
            (
                "point.go",
                "package p\n\ntype Point struct { X, Y int; Label string }\n\n\
                 func f(p Point) {\n\tp.X()\n\tp.Y()\n\tp.Label()\n}\n",
            ),
            (
                "old.html",
                "<SCRIPT>\nfunction shout() {}\nshout(1);\n</SCRIPT>\n<STYLE>\n.loud { color: red }\n</STYLE>\n\
                 <P CLASS=\"x\" class=\"loud\">\n",
            ),
            (
                "notes.md",
                "---\ntitle: x\n---\n[go](#under-dashes)\n\nUnder dashes\n---\n\n- item\n---\n\n```yaml\na: b\n---\n```\n",
            ),
        ],
    );
    check(&root, "src/main.rs", &[("crate::Con|fig", &["src/main.rs:2"])]);
    check(&root, "src/shared.rs", &[("crate::Con|fig", &["src/lib.rs:2"])]);
    check(
        &root,
        "src/only.rs",
        &[
            ("crate::Con|fig", &["src/main.rs:2"]),
            ("super::Con|fig", &["src/main.rs:2"]),
        ],
    );
    check(
        &root,
        "src/bin/tool.rs",
        &[
            ("crate::Con|fig", &["src/bin/tool.rs:2"]),
            ("mod pa|rt", &["src/bin/part.rs:1"]),
        ],
    );
    check(&root, "tests/all.rs", &[("crate::Con|fig", &["tests/all.rs:1"])]);
    check(
        &root,
        "point.go",
        &[
            ("p.|X(", &["point.go:3"]),
            ("p.|Y(", &["point.go:3"]),
            ("p.La|bel(", &["point.go:3"]),
        ],
    );
    check(
        &root,
        "old.html",
        &[("sho|ut(1)", &["old.html:2"]), ("class=\"lo|ud", &["old.html:6"])],
    );
    check(&root, "notes.md", &[("#under-|dashes", &["notes.md:6"])]);
    let notes = std::fs::read_to_string(Path::new(&root).join("notes.md")).unwrap();
    check_outline(Lang::Markdown, &notes, &[("Under dashes", DefKind::Heading)]);
}

#[test]
fn a_new_line_ends_an_arrow_without_semicolons() {
    let script = [
        "const n = 1",
        "const f = n => n",
        "console.log(n)",
        "const g = (m) => m",
        "  + m.a",
        "  .toFixed(m.b) &&",
        "  m.c",
        "const h = k => k.d",
        "  ? k.e",
        "  : `${k.f}",
        "  ${k.g}`",
        "interface T {}",
        "type Box<T> = T[]",
        "let box: T",
        "const c = 0",
        "function sum() {",
        "  if (n) {",
        "    var total = 1",
        "    let other = 2",
        "  }",
        "  const a = 1",
        "  x = 2, c = 3",
        "  return total + other + c",
        "}",
    ]
    .join("\n");
    let view = [
        "const List = item => <li",
        "  key={item.id}",
        ">",
        "  {item.name}",
        "</li>",
        "export default List",
    ]
    .join("\n");
    let root = write_project("semicolons", &[("a.ts", &script), ("view.tsx", &view)]);
    check(
        &root,
        "a.ts",
        &[
            ("console.log(|n)", &["a.ts:1"]),
            ("+ |m.a", &["a.ts:4"]),
            (".toFixed(|m.b)", &["a.ts:4"]),
            ("  |m.c", &["a.ts:4"]),
            ("? |k.e", &["a.ts:8"]),
            ("${|k.g}", &["a.ts:8"]),
            ("let box: |T", &["a.ts:12"]),
            ("return |total", &["a.ts:18"]),
            ("other + |c", &["a.ts:15"]),
        ],
    );
    check(&root, "view.tsx", &[("{|item.name}", &["view.tsx:1"])]);
}

#[test]
fn follows_scopes_and_imports_in_typescript() {
    check(
        "web",
        "src/main.ts",
        &[
            ("add|(limit, sum", &["src/lib/math.ts:4"]),
            ("return add(limit, su|m", &["src/lib/math.ts:8"]),
            ("import { ad|d", &["src/lib/math.ts:4"]),
            ("\"./lib/m|ath\";\nimport { helper", &["src/lib/math.ts:1"]),
            ("fromBarrel(renamed, helpe|r", &["src/lib/helper.ts:1"]),
            ("new Us|er", &["src/models/user.ts:5"]),
            ("us|er.rename", &["src/main.ts:14"]),
            ("user.rena|me(", &["src/models/user.ts:8"]),
            ("math.ad|d(1", &["src/lib/math.ts:4"]),
            ("legacy.star|t", &["src/legacy.js:1"]),
            ("console.log(lim|it", &["src/main.ts:19"]),
            ("return add(li|mit", &["src/main.ts:13"]),
            ("value.length + li|mit", &["src/main.ts:11"]),
            ("=> val|ue.length", &["src/main.ts:25"]),
            ("export function ru|n", &["src/main.ts:13"]),
            ("content: T| }", &["src/main.ts:29"]),
        ],
    );
}

#[test]
fn follows_reexports_and_packages() {
    check(
        "web",
        "src/main.ts",
        &[
            ("fromBarr|el(", &["src/lib/barrel.ts:1"]),
            ("fromBarrel(rena|med", &["src/lib/barrel.ts:2"]),
            ("helper, ti|ny", &["node_modules/tiny/index.js:1"]),
            // The types win over the code.
            ("tiny, typ|ed", &["node_modules/typed/dist/index.d.ts:1"]),
            (
                "typed, unlis|ted, scoped)",
                &["node_modules/typed/dist/other.d.ts:1"],
            ),
            ("unlisted, sco|ped)", &["node_modules/@scope/pkg/types.d.ts:1"]),
        ],
    );
}

#[test]
fn scans_the_project_without_ignored_files() {
    check(
        "web",
        "src/main.ts",
        &[
            ("shared|Thing()", &["src/shared.ts:1", "tests/shared.test.ts:1"]),
            ("queryAny|thing", &[]),
        ],
    );

    let root = project("web");
    let from = |text: &str| {
        find(
            Some(&root),
            &root.join("new.ts"),
            Lang::TypeScript,
            text,
            3,
            &AtomicBool::new(false),
        )
    };
    assert_eq!(from("onlyInDist()").len(), 0);
    assert_eq!(from("sharedThing()").len(), 2);

    let stop = AtomicBool::new(true);
    assert_eq!(
        find(
            Some(&root),
            &root.join("new.ts"),
            Lang::TypeScript,
            "sharedThing()",
            3,
            &stop
        ),
        []
    );
}

#[test]
fn finds_members_of_classes() {
    check(
        "web",
        "src/models/user.ts",
        &[
            ("this.na|me = name", &["src/models/user.ts:6"]),
            ("this.name = na|me", &["src/models/user.ts:8"]),
            ("this.tou|ch", &["src/models/user.ts:13"]),
            ("implements Nam|ed", &["src/models/user.ts:1"]),
        ],
    );
}

#[test]
fn follows_parents_and_leaves_the_language_alone() {
    check(
        "web",
        "src/models/admin.ts",
        &[
            ("super.ren|ame", &["src/models/user.ts:8"]),
            ("this.ren|ame", &["src/models/user.ts:8"]),
            ("boss.ren|ame", &["src/models/user.ts:8"]),
            ("boss.ma|x(", &["src/models/admin.ts:6"]),
            // `Map` and `Math` are not from here, so the methods `get` and `max` are not either.
            ("scores.ge|t(", &[]),
            ("Math.ma|x(", &[]),
            ("Map<str|ing", &[]),
            // The key of a plain object is no method.
            ("context.sa|ve", &[]),
        ],
    );
    check(
        "php",
        "app/Models/User.php",
        &[
            ("parent::sa|ve", &["app/Models/Model.php:11"]),
            ("$this->sa|ve", &["app/Models/Model.php:11"]),
            ("$this->sta|mp", &["app/Models/Stamps.php:7"]),
            ("new \\Excep|tion", &[]),
            ("namespace App\\Mod|els", &[]),
        ],
    );
    check("php", "app/Models/Stamps.php", &[("str|len(", &[])]);
    check(
        "rust",
        "src/store/item.rs",
        &[("String::ne|w", &[]), ("squa|re!", &["src/lib.rs:7"])],
    );
    check(
        "web",
        "src/ui/style.css",
        &[("co|lor: var", &[]), ("--accent: r|ed", &[])],
    );
}

#[test]
fn finds_from_templates_and_markup() {
    check(
        "web",
        "src/ui/App.vue",
        &[
            ("<UserCa|rd", &["src/ui/UserCard.vue:1"]),
            ("<user-ca|rd", &["src/ui/UserCard.vue:1"]),
            ("<GlobalBut|ton", &["src/ui/GlobalButton.vue:1"]),
            ("in peo|ple", &["src/ui/App.vue:5"]),
            ("{{ peo|ple", &["src/ui/App.vue:5"]),
            ("cho|ose(person)", &["src/ui/App.vue:6"]),
            ("choose(pers|on)", &["src/ui/App.vue:10"]),
            ("\"ca|rd wide", &["src/ui/App.vue:16"]),
            ("card wi|de", &["src/ui/style.css:2"]),
            ("= re|f(", &["node_modules/tiny/index.js:2"]),
        ],
    );
    check(
        "web",
        "src/ui/GlobalButton.vue",
        &[("this.rel|ease", &["src/ui/GlobalButton.vue:5"])],
    );
    check(
        "web",
        "src/ui/Panel.tsx",
        &[
            ("<But|ton", &["src/ui/Button.tsx:1"]),
            ("\"wi|de\"", &["src/ui/style.css:2"]),
        ],
    );
    check(
        "web",
        "src/ui/style.css",
        &[("var(--acc|ent", &["src/ui/style.css:1"])],
    );
    check(
        "web",
        "page.html",
        &[
            ("src/ui/sty|le.css", &["src/ui/style.css:1"]),
            ("/src/ma|in.ts", &["src/main.ts:1"]),
            ("class=\"wi|de", &["src/ui/style.css:2"]),
        ],
    );
}

#[test]
fn finds_in_php() {
    check(
        "php",
        "app/Http/UserController.php",
        &[
            ("Hammer as To|ol", &["vendor/acme/tools/src/Hammer.php:4"]),
            ("new To|ol", &["vendor/acme/tools/src/Hammer.php:4"]),
            ("{Model, Us|er}", &["app/Models/User.php:5"]),
            ("show(Us|er", &["app/Models/User.php:5"]),
            ("\\App\\Models\\Us|er", &["app/Models/User.php:5"]),
            ("new Old_|Thing", &["vendor/old/lib/Thing.php:2"]),
            ("$tool->str|ike", &["vendor/acme/tools/src/Hammer.php:6"]),
            ("$user->lab|el", &["app/Models/User.php:11"]),
            ("$user->sa|ve", &["app/Models/Model.php:11"]),
            ("User::RO|LE", &["app/Models/User.php:7"]),
            ("$us|er->label", &["app/Http/UserController.php:11"]),
            ("{$lab|el}", &["app/Http/UserController.php:15"]),
            ("=> $it|em", &["app/Http/UserController.php:20"]),
            ("app_helper($lab|el", &["app/Http/UserController.php:25"]),
            ("app_hel|per(", &["app/helpers.php:2"]),
            ("/../help|ers.php", &["app/helpers.php:1"]),
        ],
    );
    check(
        "php",
        "app/Models/User.php",
        &[
            ("extends Mod|el", &["app/Models/Model.php:7"]),
            ("$this->na|me", &["app/Models/User.php:9"]),
            ("$this->suf|fix", &["app/Models/User.php:24"]),
            ("self::RO|LE", &["app/Models/User.php:7"]),
        ],
    );
}

#[test]
fn finds_in_go() {
    check(
        "go",
        "cmd/main.go",
        &[
            ("store.Op|en", &["store/store.go:10"]),
            ("sto|re.Open", &["store/store.go:1"]),
            ("db.Sto|re", &["store/store.go:5"]),
            ("\"example.com/shop/st|ore\"\n)", &["store/store.go:1"]),
            ("s|.Add(\"b\")", &["cmd/main.go:11"]),
            ("s.Ad|d(\"b\")", &["store/limits.go:5", "store/store.go:14"]),
            ("s := oth|er", &["cmd/main.go:13"]),
            ("fmt.Println(s|)", &["cmd/main.go:14"]),
            ("Println(i, s|)", &["cmd/main.go:11"]),
            ("return ite|ms", &["cmd/main.go:22"]),
            ("(items []T|)", &["cmd/main.go:22"]),
        ],
    );
    check(
        "go",
        "store/store.go",
        &[
            ("s.ite|ms, item", &["store/store.go:6"]),
            ("lim|it", &["store/limits.go:3"]),
            ("*Sto|re {", &["store/store.go:5"]),
            ("items, ite|m)", &["store/store.go:14"]),
        ],
    );
}

#[test]
fn finds_in_rust() {
    check(
        "rust",
        "src/store/mod.rs",
        &[
            ("= cu|t(name)", &["src/util/text.rs:1"]),
            ("= pa|d(name)", &["src/util/text.rs:2"]),
            ("util::lo|g(", &["src/util/mod.rs:3"]),
            ("squa|re!", &["src/lib.rs:7"]),
            ("item::Item::ne|w", &["src/store/item.rs:4"]),
            ("mod it|em;", &["src/store/item.rs:1"]),
            ("Mode::Re|ad", &["src/store/mod.rs:10"]),
            ("cut(na|me)", &["src/store/mod.rs:15"]),
            ("pad(na|me)", &["src/store/mod.rs:16"]),
            ("log(na|me)", &["src/store/mod.rs:18"]),
            ("n| + Self", &["src/store/mod.rs:26"]),
            ("=> Some(n|)", &["src/store/mod.rs:28"]),
            ("match fou|nd", &["src/store/mod.rs:26"]),
            ("Self::LIM|IT", &["src/store/mod.rs:13"]),
            ("self.no|ne", &["src/store/mod.rs:34"]),
            ("text::noth|ing", &["src/util/text.rs:3"]),
        ],
    );
    check(
        "rust",
        "src/main.rs",
        &[
            ("my_shop::Sto|re", &["src/store/mod.rs:6"]),
            ("Store::op|en", &["src/store/mod.rs:15"]),
            ("store.ad|d", &["src/store/mod.rs:25"]),
        ],
    );
    check(
        "rust",
        "src/util/mod.rs",
        &[("value: T|)", &["src/util/mod.rs:3"])],
    );
}

#[test]
fn finds_in_python() {
    check(
        "python",
        "shop/store.py",
        &[
            ("h|(item)", &["shop/util.py:4"]),
            ("util.hel|per(count", &["shop/util.py:4"]),
            ("count=LIM|IT", &["shop/util.py:1"]),
            ("import De|ep", &["shop/sub/deep.py:1"]),
            ("deep.De|ep()", &["shop/sub/deep.py:1"]),
            (
                "Deep, outsi|de",
                &[".venv/lib/python3.12/site-packages/dep/__init__.py:1"],
            ),
            ("[it|em for", &["shop/store.py:16"]),
            ("h(it|em)", &["shop/store.py:15"]),
            ("self.gr|ow", &["shop/store.py:20"]),
            ("self.si|ze", &["shop/store.py:10"]),
            ("print(self.na|me", &["shop/store.py:13"]),
            ("return na|me", &["shop/store.py:30"]),
            ("inner(na|me)\n", &["shop/store.py:28"]),
            ("store.ad|d(1)", &["shop/store.py:15"]),
            ("from .ut|il", &["shop/util.py:1"]),
        ],
    );
    check(
        "python",
        "use.py",
        &[
            ("Sto|re(\"x", &["shop/store.py:9"]),
            ("import Sto|re", &["shop/store.py:9"]),
        ],
    );
}

#[test]
fn finds_links_and_styles() {
    check(
        "docs",
        "index.md",
        &[
            ("(guide|.md#", &["guide.md:3"]),
            ("[bel|ow]", &["index.md:7"]),
            ("https://exam|ple", &[]),
            ("[ref]: gui|de", &["guide.md:1"]),
        ],
    );
    check(
        "docs",
        "theme.scss",
        &[
            ("\"ba|se\"", &["_base.scss:1"]),
            ("include spa|ced", &["_base.scss:1"]),
            ("(\u{24}ga|p)", &["theme.scss:2"]),
            ("extend .pla|in", &["_base.scss:2"]),
        ],
    );
}

#[track_caller]
fn check_outline(lang: Lang, text: &str, expected: &[(&str, DefKind)]) {
    let defs = outline(lang, text);
    let found: Vec<_> = defs
        .iter()
        .map(|def| (&text[def.name.clone()], def.kind))
        .collect();
    assert_eq!(found, expected);

    for def in &defs {
        assert_eq!(
            def.line,
            text[..def.name.start].matches('\n').count(),
            "line of {def:?}"
        );
    }
}

#[test]
fn outlines_leave_out_locals_strings_and_comments() {
    use DefKind::*;

    check_outline(
        Lang::TypeScript,
        "// function no() {}\nconst s = 'function no() {}';\nlet a = 1, b = (x) => x;\nfunction f(p) { const no = 1; }\n\
         class C<T> { x = 1; static m() { let no; } get g() { return 1 } }\ninterface I { y?: number }\n\
         type T = string; enum E { A, B = 2 }\nexport default { methods: { go() {} } }",
        &[
            ("s", Constant),
            ("a", Variable),
            ("b", Function),
            ("f", Function),
            ("C", Type),
            ("x", Variable),
            ("m", Method),
            ("g", Method),
            ("I", Type),
            ("y", Variable),
            ("T", Type),
            ("E", Type),
            ("A", Constant),
            ("B", Constant),
            ("go", Method),
        ],
    );
    check_outline(
        Lang::Php,
        "<p>function no</p><?php\nconst A = 1; interface I { function m(); }\ntrait T { private $p; }\n\
         function f($no) { $no2 = fn($x) => $x; } # function no() {}\n$v = 'class No {}';",
        &[
            ("A", Constant),
            ("I", Type),
            ("m", Method),
            ("T", Type),
            ("$p", Variable),
            ("f", Function),
            ("$v", Variable),
        ],
    );
    check_outline(
        Lang::Go,
        "package main\ntype (\n\tA struct { x int }\n\tB = int\n)\nvar c, d = 1, 2\nconst E = `func no()`\n\
         func (a *A) M() { no := 1 }\nfunc F() {}",
        &[
            ("A", Type),
            ("x", Variable),
            ("B", Type),
            ("c", Variable),
            ("d", Variable),
            ("E", Constant),
            ("M", Method),
            ("F", Function),
        ],
    );
    check_outline(
        Lang::Rust,
        "struct S { a: u8 }\nenum E { A(u8), B { no: u8 } }\ntrait T { fn m(&self); }\nimpl T for S { fn m(&self) { let no = |x| x; } }\n\
         const C: &str = \"fn no() {}\";\nstatic D: u8 = 1;\ntype N = u8;\nmacro_rules! mac { () => {} }\nmod sub { pub fn f() {} }",
        &[
            ("S", Type),
            ("a", Variable),
            ("E", Type),
            ("A", Constant),
            ("B", Constant),
            ("T", Type),
            ("m", Method),
            ("m", Method),
            ("C", Constant),
            ("D", Constant),
            ("N", Type),
            ("mac", Function),
            ("sub", Type),
            ("f", Function),
        ],
    );
    check_outline(
        Lang::Python,
        "\"\"\"def no(): pass\"\"\"\nAB = 1\na = b = 2\nclass C:\n    x: int = 1\n    def m(self):\n        no = 1\n        self.y = 2\n\
         def f(no):\n    for no2 in no: pass\na = 3\n",
        &[
            ("AB", Constant),
            ("a", Variable),
            ("b", Variable),
            ("C", Type),
            ("x", Variable),
            ("m", Method),
            ("y", Variable),
            ("f", Function),
        ],
    );
    check_outline(
        Lang::Css,
        ".a, #b:hover { color: red } ul { }\n@media print { .c > li {} }",
        &[
            (".a", Selector),
            ("#b", Selector),
            ("ul", Selector),
            (".c", Selector),
        ],
    );
    check_outline(
        Lang::Markdown,
        "# One #\n```sh\n# no\n```\nTwo\n===\n",
        &[("One", Heading), ("Two", Heading)],
    );
    check_outline(
        Lang::Vue,
        "<template><p>function no() {}</p></template>\n<script>\nfunction yes() {}\n</script>\n<style>\n.x {}\n</style>",
        &[("yes", Function), (".x", Selector)],
    );
}

#[test]
fn finds_the_word_at_an_offset() {
    let word = |lang, text: &'static str, offset| word_at(lang, text, offset).map(|range| &text[range]);

    assert_eq!(word(Lang::Php, "$name->x", 0), Some("$name"));
    assert_eq!(word(Lang::Php, "$name->x", 5), Some("$name"));
    assert_eq!(word(Lang::Php, "$name->x", 7), Some("x"));
    assert_eq!(word(Lang::Php, "\"$a$b\"", 2), Some("$a"));
    assert_eq!(word(Lang::Css, ".foo-bar:x", 5), Some("foo-bar"));
    assert_eq!(word(Lang::Css, "var(--a-b)", 6), Some("--a-b"));
    assert_eq!(word(Lang::TypeScript, "a-b", 1), Some("a"));
    assert_eq!(word(Lang::Rust, "héllo()", 2), Some("héllo"));
    assert_eq!(word(Lang::Rust, "a + b", 2), None);
    assert_eq!(word(Lang::Rust, "x 12", 3), None);
    assert_eq!(word(Lang::Rust, "ab", 99), Some("ab"));
    assert_eq!(word(Lang::Rust, "", 0), None);
}

/// Broken code at every offset, also in the middle of a character.
#[test]
fn never_panics_on_broken_code() {
    let folder = project("lang");
    let cancel = AtomicBool::new(false);

    for entry in std::fs::read_dir(&folder).unwrap() {
        let path = entry.unwrap().path();
        let lines = std::fs::read_to_string(&path).unwrap();
        let lang = Lang::detect(&path, "");

        for text in [lines.replace('\n', "\r\n"), lines] {
            for cut in (0..text.len()).step_by(97) {
                let cut = text.floor_char_boundary(cut);
                let broken = format!("{}é]}})({}", &text[cut..], &text[..cut]);
                outline(lang, &broken);

                for offset in [0, cut, cut + 1, broken.len() - cut, broken.len() + 5] {
                    word_at(lang, &broken, offset);
                    find(None, &path, lang, &broken, offset, &cancel);
                }
            }
        }
    }
}

/// Generated code repeats itself, and a look ahead must not make that quadratic.
#[test]
fn outlines_long_files_in_linear_time() {
    let start = std::time::Instant::now();
    let cases = [
        (Lang::TypeScript, "a=>"),
        (Lang::TypeScript, "x=("),
        (Lang::TypeScript, "class A{b:"),
        (Lang::TypeScript, "const a=b "),
        (Lang::TypeScript, "f<a,"),
        (Lang::TypeScript, "import {a "),
        (Lang::TypeScript, "function f(a:{"),
        (Lang::Php, "$a,"),
        (Lang::Php, "function f($a){"),
        (Lang::Go, "a := b "),
        (Lang::Go, "func (a b) c(d e) {\n"),
        (Lang::Rust, "|a"),
        (Lang::Rust, "let a = b "),
        (Lang::Rust, "x => {"),
        (Lang::Rust, "fn f() { let a = 1;"),
        (Lang::Rust, "use a::{b,"),
        (Lang::Python, "def f(a): "),
        (Lang::Python, "def f(a):\n x = 1\n"),
        (Lang::Python, "[a for a in "),
        (Lang::Css, "a{b:c}.d,"),
        (Lang::Markdown, "# a\n"),
        (Lang::Vue, "<a v-for=\"b in c\">"),
        (Lang::Vue, "<a></b>"),
        // One recursion for each would exhaust the stack.
        (Lang::Python, "a="),
        (Lang::Python, "a = b = \n"),
        (Lang::Python, "def a"),
        (Lang::Php, "const A = "),
        (Lang::Php, "function a("),
        (Lang::Rust, "struct A {"),
        (Lang::TypeScript, "class A<"),
        (Lang::TypeScript, "const a: b<"),
        (Lang::TypeScript, "class A {static\n"),
        (Lang::Go, "func f(a, b, "),
        (Lang::Rust, "impl A where "),
    ];

    for (lang, part) in cases {
        let before = start.elapsed();
        let head = if lang == Lang::Php { "<?php " } else { "" };
        outline(lang, &format!("{head}{}", part.repeat((1 << 19) / part.len())));
        let took = start.elapsed() - before;
        assert!(took.as_secs() < 5, "{part:?} took {took:?}");
    }
}

/// Heads inside the heads before them, and many on one long line.
#[test]
fn outlines_nested_heads_in_linear_time() {
    for (lang, open, close, count) in [
        (Lang::Rust, "fn a(", "){}", 50_000),
        (Lang::Go, "func (", ") a{}", 100_000),
        (Lang::Python, "def f(a): ", "", 400_000),
    ] {
        let start = std::time::Instant::now();
        outline(lang, &format!("{}{}", open.repeat(count), close.repeat(count)));
        let took = start.elapsed();
        assert!(took.as_secs() < 5, "{open:?} took {took:?}");
    }
}

/// A macro as in the bindings for C libraries lists many heads with no body. The functions after
/// it must not pay for them.
#[test]
fn a_list_of_heads_in_a_macro_leaves_the_rest_of_the_file_alone() {
    let script = format!(
        "external! {{\n{}}}\nfn last(wanted: u8) {{\n    wanted;\n}}\n",
        "fn a(x: u8) -> u8,\n".repeat(1000)
    );
    let root = write_project("heads", &[("a.rs", &script)]);
    check(&root, "a.rs", &[("    |wanted;", &["a.rs:1003"])]);
}

#[test]
fn python_statements_go_on_in_strings_and_brackets() {
    use DefKind::*;

    let expected = [("A", Type), ("f", Method), ("g", Method)];
    let method = |body: &str| format!("class A:\n    def f{body}\n\n    def g(self):\n        pass\n");

    for body in [
        "(self):\n        q = \"\"\"\nSELECT 1\n\"\"\"\n        y = 2",
        "(self):\n        \"\"\"Doc\nnot indented\n\"\"\"\n        y = 2",
        "(self):\n        q = f\"\"\"\n{self}\n\"\"\"\n        y = 2",
        "(self):\n        q = 'a \\\nb'\n        y = 2",
        "(self):\n        q = 1 + \\\n2\n        y = 2",
        "(\n        self,\n    ) -> None:\n        y = 2",
    ] {
        check_outline(Lang::Python, &method(body), &expected);
    }

    // A call that is still typed must not take the rest of the file.
    check_outline(
        Lang::Python,
        "def f():\n    g(\n\ndef h():\n    pass\n",
        &[("f", Function), ("h", Function)],
    );
    // A backslash in a comment joins nothing.
    check_outline(
        Lang::Python,
        "class A:\n    def f(self):\n        pass  # \\\n    def g(self):\n        pass\n",
        &expected,
    );
    let root = write_project(
        "python-blocks",
        &[(
            "a.py",
            "def f():\n    wanted = 1\n    q = g(\"\"\"\nx\n\"\"\",\n2)\n    return wanted\n",
        )],
    );
    check(&root, "a.py", &[("return |wanted", &["a.py:2"])]);
}

#[test]
fn rust_variants_with_attributes_are_found() {
    use DefKind::*;

    check_outline(
        Lang::Rust,
        "enum E {\n    #[error(\"x\")]\n    First,\n    #[default]\n    Second(u8),\n    /// doc\n    #[cfg_attr(a, serde(rename = \"t\"))]\n    Third { a: u8 },\n    Last,\n}\n",
        &[
            ("E", Type),
            ("First", Constant),
            ("Second", Constant),
            ("Third", Constant),
            ("Last", Constant),
        ],
    );
}

/// The folders above the project say nothing about which of its files are tests or builds.
#[test]
fn builds_come_last_also_in_a_project_below_such_a_folder() {
    let root = write_project(
        "examples/ordered",
        &[
            ("dist/out.ts", "export function wanted() {}"),
            ("dist/use.ts", "wanted();"),
            ("src/a/b/real.ts", "export function wanted() {}"),
        ],
    );
    check(
        &root,
        "dist/use.ts",
        &[("want|ed()", &["src/a/b/real.ts:1", "dist/out.ts:1"])],
    );
}

#[test]
fn from_dot_import_stays_in_the_package() {
    let root = write_project(
        "python-dot",
        &[
            ("pkg.py", "db = 1\n"),
            ("pkg/__init__.py", ""),
            ("pkg/db.py", ""),
            ("pkg/views.py", "from . import db\n"),
        ],
    );
    check(&root, "pkg/views.py", &[("import d|b", &["pkg/db.py:1"])]);
}

#[test]
fn a_path_back_into_the_file_reads_its_unsaved_text() {
    let root = write_project(
        "unsaved",
        &[
            ("Cargo.toml", "[package]\nname = \"p\"\n"),
            (
                "src/store.rs",
                "pub struct Store;\nimpl Store {\n    pub fn open() {}\n}\n",
            ),
        ],
    );
    let root = Path::new(&root);
    let text = "\n\npub struct Store;\nimpl Store {\n    pub fn open() {}\n}\nfn f() {\n    self::Store::open();\n}\n";
    let path = root.join("src/store.rs");
    let at = text.find("open();").unwrap();
    let found = find(Some(root), &path, Lang::Rust, text, at, &AtomicBool::new(false));

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].line, 4);
}
