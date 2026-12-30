use kilat_core::definition::{DefKind, find, outline, word_at};
use kilat_core::syntax::Lang;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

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
        let text = std::fs::read_to_string(&path).unwrap();
        let lang = Lang::detect(&path, "");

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
    ];

    for (lang, part) in cases {
        let before = start.elapsed();
        outline(lang, &part.repeat((1 << 18) / part.len()));
        let took = start.elapsed() - before;
        assert!(took.as_secs() < 5, "{part:?} took {took:?}");
    }
}
