use kilat_core::syntax::{Highlighter, Kind, Lang, Span, StateId};
use std::path::Path;

/// Highlights the text and gives each piece with its kind.
fn pieces(lang: Lang, text: &str) -> Vec<(&str, Kind)> {
    let mut highlighter = Highlighter::new(lang);
    let mut state = StateId(0);
    let mut spans = Vec::new();
    let mut pieces = Vec::new();

    for line in text.lines() {
        state = highlighter.line(state, line, &mut spans);
        assert_covers(line, &spans);
        let mut start = 0;

        for span in &spans {
            pieces.push((&line[start..span.end as usize], span.kind));
            start = span.end as usize;
        }
    }

    pieces
}

/// The spans cover the line without gaps and end between characters.
#[track_caller]
fn assert_covers(line: &str, spans: &[Span]) {
    let mut start = 0;

    for span in spans {
        let end = span.end as usize;
        assert!(end > start && line.is_char_boundary(end), "{spans:?} in {line:?}");
        start = end;
    }

    assert_eq!(start, line.len(), "{spans:?} in {line:?}");
}

/// Looks for each expected piece after the one before it and compares its kind. Pieces that are
/// not expected may stand in between.
#[track_caller]
fn check(lang: Lang, text: &str, expected: &[(&str, Kind)]) {
    let pieces = pieces(lang, text);
    let mut rest = pieces.iter();

    for (word, kind) in expected {
        match rest.find(|(piece, _)| piece == word) {
            Some((_, found)) => assert_eq!(found, kind, "{word:?} in {pieces:?}"),
            None => panic!("no {word:?} in {pieces:?}"),
        }
    }
}

use Kind::*;

#[test]
fn javascript_words() {
    check(
        Lang::JavaScript,
        "const run = async (a) => obj.key.call(a, MAX_SIZE, new Map());",
        &[
            ("const", Keyword),
            ("run", Function),
            ("async", Keyword),
            ("a", Variable),
            ("=>", Operator),
            ("obj", Variable),
            ("key", Property),
            ("call", Function),
            ("MAX_SIZE", Constant),
            ("new", Keyword),
            ("Map", Type),
        ],
    );
    check(
        Lang::JavaScript,
        "x = { a: 1, 'b-c': 2, get d() { return this.e }, delete() {}, if: c ? t : f };",
        &[
            ("a", Property),
            ("'b-c'", Property),
            ("get", Keyword),
            ("d", Function),
            ("return", Keyword),
            ("this", SpecialVariable),
            ("e", Property),
            ("delete", Function),
            ("if", Property),
            ("c", Variable),
            ("t", Variable),
            ("f", Variable),
        ],
    );
    check(
        Lang::JavaScript,
        "#!/usr/bin/env node\nimport { a as b } from 'x';\nconst from = of;",
        &[
            ("#!/usr/bin/env node", Comment),
            ("as", Keyword),
            ("from", Keyword),
            ("'x'", String),
            ("from", Variable),
            ("of", Variable),
        ],
    );
}

#[test]
fn javascript_regex_against_division() {
    check(
        Lang::JavaScript,
        "a = b / c / d",
        &[("/", Operator), ("c", Variable), ("/", Operator)],
    );
    check(
        Lang::JavaScript,
        "a = /[/]x\\//g.test(s)",
        &[("/[/]x\\//g", Escape), ("test", Function)],
    );
    check(
        Lang::JavaScript,
        "f(/a/, (b) / 2, c[0] / 2)",
        &[("/a/", Escape), ("/", Operator), ("/", Operator)],
    );
    check(Lang::JavaScript, "return /a/", &[("/a/", Escape)]);
    check(
        Lang::JavaScript,
        "a = [\n  /x'/,\n]\nconst b = 1",
        &[("/x'/", Escape), ("const", Keyword)],
    );
}

#[test]
fn javascript_templates() {
    check(
        Lang::JavaScript,
        "x = `a ${b + `c ${ {d: 1}.d } e`} \\n\nstill ${f}` + g",
        &[
            ("`a ", String),
            ("${", Punctuation),
            ("b", Variable),
            ("`c ", String),
            ("d", Property),
            ("1", Number),
            ("d", Property),
            (" e`", String),
            ("\\n", Escape),
            ("still ", String),
            ("f", Variable),
            ("`", String),
            ("g", Variable),
        ],
    );
}

#[test]
fn jsx_nests() {
    check(
        Lang::Jsx,
        "const A = () => (\n  <>\n    <div className=\"a\" {...p} on={() => <b>hi {n}</b>}>It's {x < y} &amp;</div>\n  </>\n);\nlet z = a < b;",
        &[
            ("A", Function),
            ("div", Tag),
            ("className", Attribute),
            ("\"a\"", String),
            ("...", Operator),
            ("p", Variable),
            ("on", Attribute),
            ("b", Tag),
            ("hi ", Text),
            ("n", Variable),
            ("b", Tag),
            ("It's ", Text),
            ("<", Operator),
            ("&amp;", Escape),
            ("div", Tag),
            ("let", Keyword),
            ("a", Variable),
            ("<", Operator),
            ("b", Variable),
        ],
    );
}

#[test]
fn typescript_types() {
    check(
        Lang::TypeScript,
        "type A<T extends object = {}> = { b?: string; c: (d: number) => void } & Array<T>;",
        &[
            ("type", Keyword),
            ("A", Type),
            ("T", Type),
            ("extends", Keyword),
            ("object", Type),
            ("b", Property),
            ("string", Type),
            ("c", Function),
            ("d", Variable),
            ("number", Type),
            ("void", Type),
            ("Array", Type),
        ],
    );
    check(
        Lang::TypeScript,
        "abstract class A<T = {}> extends B implements C {\n  private readonly x: string = f<number>(1);\n  type = 1;\n  async delete(): Promise<void> {}\n}",
        &[
            ("abstract", Keyword),
            ("class", Keyword),
            ("implements", Keyword),
            ("private", Keyword),
            ("x", Property),
            ("f", Function),
            ("number", Type),
            ("type", Property),
            ("delete", Function),
            ("void", Type),
        ],
    );
    check(
        Lang::TypeScript,
        "const type = 1; type.x = a as unknown; enum E { A, B = 2 } @Dec() class X {} function f(v): v is Y {}",
        &[
            ("type", Variable),
            ("type", Variable),
            ("as", Keyword),
            ("unknown", Type),
            ("enum", Keyword),
            ("A", Constant),
            ("B", Constant),
            ("@Dec", Attribute),
            ("is", Keyword),
        ],
    );
    check(
        Lang::Tsx,
        "const f = <T,>(x: T) => <p>{x}</p>;",
        &[
            ("f", Function),
            ("T", Type),
            ("T", Type),
            ("p", Tag),
            ("x", Variable),
        ],
    );
}

#[test]
fn doc_comments() {
    check(
        Lang::TypeScript,
        "/**\n * Text\n * @param {string} name the name\n */\nx",
        &[
            ("/**", DocComment),
            ("@param", Keyword),
            ("{string}", Type),
            ("name", Variable),
            (" */", DocComment),
            ("x", Variable),
        ],
    );
    check(
        Lang::Php,
        "<?php /** @return */\n/**\n * @param int $a text\n */ $b;",
        &[
            ("@param", Keyword),
            ("int", Type),
            ("$a", Variable),
            (" text", DocComment),
            ("$b", Variable),
        ],
    );
}

#[test]
fn php_in_html() {
    check(
        Lang::Php,
        "<p class=\"<?= $a ?>\">hi</p>\n<?php\necho 'x'; // c ?><b>",
        &[
            ("p", Tag),
            ("class", Attribute),
            ("<?=", Tag),
            ("$a", Variable),
            ("?>", Tag),
            ("hi", Text),
            ("<?php", Tag),
            ("echo", Keyword),
            ("// c ", Comment),
            ("?>", Tag),
            ("b", Tag),
        ],
    );
}

#[test]
fn php_code() {
    check(
        Lang::Php,
        "<?php\nnamespace App\\Models;\n#[Route('/x')]\nfinal class User extends Model {\n  const string ROLE = 'a';\n  function list(?int $x, Foo|null $y): static { return $this->name(b: 1)::MAX; }\n}\nenum E: string { case Up = 'u'; }\n$f = fn($a) => match(true) { $a instanceof Foo => null, default => $a ? A : self::$b };",
        &[
            ("namespace", Keyword),
            ("App", Type),
            ("Models", Type),
            ("#[Route", Attribute),
            ("final", Keyword),
            ("User", Type),
            ("string", Type),
            ("ROLE", Constant),
            ("list", Function),
            ("int", Type),
            ("$x", Variable),
            ("Foo", Type),
            ("$this", SpecialVariable),
            ("name", Function),
            ("b", Property),
            ("MAX", Constant),
            ("enum", Keyword),
            ("E", Type),
            ("Up", Constant),
            ("fn", Keyword),
            ("match", Keyword),
            ("instanceof", Keyword),
            ("Foo", Type),
            ("null", Constant),
            ("default", Keyword),
            ("A", Type),
            ("self", SpecialVariable),
        ],
    );
}

#[test]
fn php_strings() {
    check(
        Lang::Php,
        "<?php \"a $b[0] $c->d {$e->f('x')} \\n \\$no ${g}\" . 'no $h';",
        &[
            ("\"a ", String),
            ("$b", Variable),
            ("0", Number),
            ("$c", Variable),
            ("d", Property),
            ("$e", Variable),
            ("f", Function),
            ("'x'", String),
            ("\\n", Escape),
            ("\\$", Escape),
            ("no ", String),
            ("g", Variable),
            ("'no $h'", String),
        ],
    );
    check(
        Lang::Php,
        "<?php\n$a = <<<SQL\n  SELECT $b\n  SQL_NOT\n  SQL . $c;\n$d = <<<'X'\n$no\nX;\nreturn;",
        &[
            ("<<<SQL", String),
            ("$b", Variable),
            ("  SQL_NOT", String),
            ("SQL", String),
            ("$c", Variable),
            ("$no", String),
            ("X", String),
            ("return", Keyword),
        ],
    );
}

#[test]
fn blade_templates() {
    check(
        Lang::Php,
        "{{-- c --}}\n@if ($a > 1)\n  <p class=\"x {{ $b }}\">{!! $c->d !!} me@x.org</p>\n@endif",
        &[
            ("{{-- c --}}", Comment),
            ("@if", Keyword),
            ("$a", Variable),
            ("$b", Variable),
            ("d", Property),
            (" me@x.org", Text),
            ("@endif", Keyword),
        ],
    );
}

#[test]
fn go_code() {
    check(
        Lang::Go,
        "type A struct {\n\tName string `json:\"n\"`\n\tnext *http.Server\n}\nfunc (a *A) Run(x []int, f func(B) error) (n int) {\n\ty := A{Name: \"a\\n\"}\n\tr := 'x'\n\tz := `raw \\n\nmore`\n\treturn y.next.Get(nil)\n}",
        &[
            ("A", Type),
            ("struct", Keyword),
            ("Name", Property),
            ("string", Type),
            ("`json:\"n\"`", String),
            ("next", Property),
            ("http", Variable),
            ("Server", Type),
            ("func", Keyword),
            ("a", Variable),
            ("A", Type),
            ("Run", Function),
            ("x", Variable),
            ("int", Type),
            ("B", Type),
            ("error", Type),
            ("A", Type),
            ("Name", Property),
            ("\\n", Escape),
            ("'x'", String),
            ("`raw \\n", String),
            ("more`", String),
            ("next", Property),
            ("Get", Function),
            ("nil", Constant),
        ],
    );
}

#[test]
fn rust_code() {
    check(
        Lang::Rust,
        "fn a<'x>()",
        &[("fn", Keyword), ("a", Function), ("'x", Attribute)],
    );
    check(
        Lang::Rust,
        "let c = 'a'; let d = '\\''; let e: &'a str = \"x\\u{1F}\"; b'x'; 'é';",
        &[
            ("'a'", String),
            ("\\'", Escape),
            ("'a", Attribute),
            ("str", Type),
            ("\\u{1F}", Escape),
            ("b'x'", String),
            ("'é'", String),
        ],
    );
    check(
        Lang::Rust,
        "r##\"a \"# b\nc\"## + 1 /* a /* b */ c\n*/ x /// doc",
        &[
            ("r##\"a \"# b", String),
            ("c\"##", String),
            ("1", Number),
            ("/* a /* b */ c", Comment),
            ("*/", Comment),
            ("x", Variable),
            ("/// doc", DocComment),
        ],
    );
    check(
        Lang::Rust,
        "#[derive(A, B)]\n#[doc = \"]\"]\nstruct S { f: u8 }\nimpl S { fn g(&self, h: u8) -> Self { println!(\"a\"); self.f.pow::<u8>(1); K::new(r#type) } }",
        &[
            ("#[derive(A, B)]", Attribute),
            ("\"]\"", String),
            ("struct", Keyword),
            ("S", Type),
            ("f", Property),
            ("u8", Type),
            ("g", Function),
            ("self", SpecialVariable),
            ("h", Variable),
            ("Self", Type),
            ("println", Function),
            ("f", Property),
            ("pow", Function),
            ("K", Type),
            ("new", Function),
            ("r#type", Variable),
        ],
    );
}

#[test]
fn python_code() {
    check(
        Lang::Python,
        "\"\"\"Doc\nmore\"\"\"\n@app.route('/')\nasync def run(self, x: int = 1) -> None:\n    match x:\n        case 1: pass\n    match = f(end='a')\n    type X = int\n    return self.y, __name__, A_B, Foo()",
        &[
            ("\"\"\"Doc", DocComment),
            ("more\"\"\"", DocComment),
            ("@app.route", Attribute),
            ("def", Keyword),
            ("run", Function),
            ("self", SpecialVariable),
            ("int", Type),
            ("None", Constant),
            ("match", Keyword),
            ("case", Keyword),
            ("match", Variable),
            ("f", Function),
            ("end", Property),
            ("type", Keyword),
            ("X", Type),
            ("y", Property),
            ("__name__", SpecialVariable),
            ("A_B", Constant),
            ("Foo", Type),
        ],
    );
}

#[test]
fn python_strings() {
    check(
        Lang::Python,
        "f\"a {b['c']!r:>{d}} {{e}} {x + f'{y}'} \\n\" + rb'\\d'",
        &[
            ("f\"a ", String),
            ("b", Variable),
            ("'c'", String),
            ("d", Variable),
            ("{{", Escape),
            ("e", String),
            ("}}", Escape),
            ("x", Variable),
            ("y", Variable),
            ("\\n", Escape),
            ("rb'\\d'", String),
        ],
    );
    // A broken string must not swallow the next line.
    check(
        Lang::Python,
        "a = f'{b\nc = 1",
        &[("b", Variable), ("c", Variable), ("1", Number)],
    );
    check(Lang::Python, "a = 'b\nc = 1", &[("'b", String), ("c", Variable)]);
    check(
        Lang::Python,
        "a = '''b\nc = 1''' + d",
        &[("c = 1'''", String), ("d", Variable)],
    );
}

#[test]
fn html_with_scripts_and_styles() {
    check(
        Lang::Html,
        "<!-- a\nb --><p id=\"x\" hidden>a &lt; b</p>\n<style>a:hover { color: red }</style>\n<script>let s = '<p>';\nf(`a`)</script><script type=\"application/json\">{\"k\": 1}</script><script lang=\"ts\">let n: number</script><i>",
        &[
            ("<!-- a", Comment),
            ("b -->", Comment),
            ("p", Tag),
            ("id", Attribute),
            ("\"x\"", String),
            ("hidden", Attribute),
            ("&lt;", Escape),
            ("a", Tag),
            (":hover", Keyword),
            ("color", Property),
            ("red", Constant),
            ("style", Tag),
            ("let", Keyword),
            ("'<p>'", String),
            ("f", Function),
            ("`a`", String),
            ("script", Tag),
            ("\"k\"", Property),
            ("script", Tag),
            ("number", Type),
            ("i", Tag),
        ],
    );
}

#[test]
fn only_the_whole_closing_tag_ends_a_script() {
    check(
        Lang::Html,
        "<script>\nlet a = \"</scripture>\"; let b;\n</script\n><b>",
        &[("let", Keyword), ("let", Keyword), ("script", Tag), ("b", Tag)],
    );
}

#[test]
fn vue_files() {
    check(
        Lang::Vue,
        "<script setup lang=\"ts\">\nconst a = ref<number>(0)\n</script>\n<template>\n  <Foo :class=\"{ b: c > 1 }\" @click=\"d(1)\" v-if=\"e\" #item=\"{ f }\" g=\"h\">{{ i.toFixed(2) }} j</Foo>\n</template>\n<style lang=\"scss\">\n$k: 1px; .l { &:hover { color: $k } } // m\n</style>",
        &[
            ("const", Keyword),
            ("ref", Function),
            ("number", Type),
            ("script", Tag),
            ("Foo", Tag),
            (":class", Attribute),
            ("b", Property),
            ("c", Variable),
            ("@click", Attribute),
            ("d", Function),
            ("e", Variable),
            ("#item", Attribute),
            ("f", Variable),
            ("g", Attribute),
            ("\"h\"", String),
            ("i", Variable),
            ("toFixed", Function),
            (" j", Text),
            ("Foo", Tag),
            ("$k", Variable),
            (".l", Attribute),
            ("color", Property),
            ("$k", Variable),
            ("// m", Comment),
            ("style", Tag),
        ],
    );
}

#[test]
fn css_and_scss() {
    check(
        Lang::Css,
        "@media screen and (min-width: 10px) {\n  a#b.c-d:not(.e)::before, [type=\"x\"] > * { --f: #fff; margin: -1.5em calc(100% - var(--f)) !important; background: url(data:a;b//c) }\n}",
        &[
            ("@media", Keyword),
            ("and", Keyword),
            ("min-width", Property),
            ("10", Number),
            ("px", Keyword),
            ("a", Tag),
            ("#b.c-d", Attribute),
            (":not", Keyword),
            (".e", Attribute),
            ("::before", Keyword),
            ("type", Attribute),
            ("\"x\"", String),
            ("*", Tag),
            ("--f", Variable),
            ("#fff", Number),
            ("margin", Property),
            ("-1.5", Number),
            ("em", Keyword),
            ("calc", Function),
            ("var", Function),
            ("--f", Variable),
            ("!important", Keyword),
            ("url", Function),
            ("data:a;b//c", String),
        ],
    );
    check(
        Lang::Scss,
        "$a: 1px; // c\n@mixin m($b) { width: $b }\n.x { a:hover { color: red } color: red\n  top: 0;\n  &-y { @include m($a); .i-#{$a} {} } }\n.md\\:w-1\\/2 { }",
        &[
            ("$a", Variable),
            ("// c", Comment),
            ("m", Function),
            (".x", Attribute),
            ("a", Tag),
            (":hover", Keyword),
            ("color", Property),
            ("color", Property),
            ("top", Property),
            ("&", SpecialVariable),
            ("-y", Attribute),
            ("@include", Keyword),
            ("m", Function),
            ("$a", Variable),
            (".md\\:w-1\\/2", Attribute),
        ],
    );
}

#[test]
fn markdown_blocks_and_text() {
    check(
        Lang::Markdown,
        "---\ntitle: x\n---\n# A `b`\n- [x] **bold** and *em* `c*d*` snake_case_x 2 * 3 * 4\n> [t](u \"v\") ![i](j) https://k.l \\*\n\n| a |\n|---|\n",
        &[
            ("title", Property),
            ("x", String),
            ("# A `b`", Heading),
            ("[x]", Constant),
            ("**bold**", Strong),
            ("*em*", Emphasis),
            ("`c*d*`", Code),
            (" snake_case_x 2 * 3 * 4", Text),
            (">", Punctuation),
            ("t", Link),
            ("u \"v\"", String),
            ("i", Link),
            ("https://k.l", Link),
            ("\\*", Escape),
            ("|---|", Punctuation),
        ],
    );
    check(
        Lang::Markdown,
        "```rust\nfn a() { /*\n```\ntext\n~~~~js\nlet b = `\n~~~\n~~~~\n# c\n---",
        &[
            ("rust", Attribute),
            ("fn", Keyword),
            ("/*", Comment),
            ("```", Punctuation),
            ("text", Text),
            ("let", Keyword),
            ("~~~", String),
            ("~~~~", Punctuation),
            ("# c", Heading),
            ("---", Punctuation),
        ],
    );
}

#[test]
fn markdown_headings_with_a_line_below() {
    check(
        Lang::Markdown,
        "Title\n---\n\n---\n- item\n---\n",
        &[("---", Heading), ("---", Punctuation), ("---", Punctuation)],
    );
}

#[test]
fn data_files() {
    check(
        Lang::Json,
        "{ \"a\": \"b\\n\", // c\n \"d\": [1.5e3, true, null] }",
        &[
            ("\"a\"", Property),
            ("\\n", Escape),
            ("// c", Comment),
            ("\"d\"", Property),
            ("1.5e3", Number),
            ("true", Constant),
            ("null", Constant),
        ],
    );
    check(
        Lang::Yaml,
        "a: b # c\nd: http://e/#f\ng:\n  - h: 'i''j'\n    k: |\n      l: m\n\n      n\n    o: 5\np: {q: true, r: [s]}\n",
        &[
            ("a", Property),
            ("b", String),
            ("# c", Comment),
            ("http://e/#f", String),
            ("h", Property),
            ("''", Escape),
            ("k", Property),
            ("      l: m", String),
            ("      n", String),
            ("o", Property),
            ("5", Number),
            ("q", Property),
            ("true", Constant),
            ("s", String),
        ],
    );
    check(
        Lang::Toml,
        "[a.b] # c\nd = \"e\\t\"\nf = [\n  1, # g\n]\nh = { i = 2026-01-01 }\nj = '''\nk = 1\n'''\nl = true\nDB=x$Y",
        &[
            ("a.b", Type),
            ("# c", Comment),
            ("d", Property),
            ("\\t", Escape),
            ("1", Number),
            ("h", Property),
            ("i", Property),
            ("2026-01-01", Number),
            ("k = 1", String),
            ("l", Property),
            ("true", Constant),
            ("DB", Property),
            ("$Y", Variable),
        ],
    );
}

#[test]
fn shell_and_sql_and_xml() {
    check(
        Lang::Shell,
        "A=1 run -x \"$B ${C:-d} $(date +%s)\" 'no $e' | f # g\nif [ $# -gt 2 ]; then echo h; fi\ncat <<EOF | sort\n$I x\nEOF\ncat <<'EOF'\n$J\nEOF\nexport K=2",
        &[
            ("A", Variable),
            ("run", Function),
            ("-x", Attribute),
            ("$B", Variable),
            ("C", Variable),
            ("date", Function),
            ("'no $e'", String),
            ("f", Function),
            ("# g", Comment),
            ("if", Keyword),
            ("$#", Variable),
            ("then", Keyword),
            ("echo", Function),
            ("sort", Function),
            ("$I", Variable),
            ("EOF", String),
            ("$J", String),
            ("export", Keyword),
            ("K", Variable),
        ],
    );
    check(
        Lang::Shell,
        "FROM node:20 AS x\nRUN npm ci",
        &[("FROM", Keyword), ("AS", Keyword), ("npm", Function)],
    );
    check(
        Lang::Sql,
        "SELECT u.id, count(*) FROM users u WHERE a = 'it''s\nb' -- c\ncreate table t (n int);",
        &[
            ("SELECT", Keyword),
            ("id", Property),
            ("count", Function),
            ("users", Type),
            ("''", Escape),
            ("b'", String),
            ("-- c", Comment),
            ("create", Keyword),
            ("t", Type),
            ("int", Type),
        ],
    );
    check(
        Lang::Xml,
        "<?xml version=\"1.0\"?>\n<a:b c='d'><![CDATA[<e>\n]]></a:b><script>x</script>",
        &[
            ("<?xml", Keyword),
            ("version", Attribute),
            ("a:b", Tag),
            ("c", Attribute),
            ("'d'", String),
            ("<e>", String),
            ("]]>", Keyword),
            ("a:b", Tag),
            ("x", Text),
        ],
    );
}

#[test]
fn csharp() {
    check(
        Lang::CSharp,
        "[Serializable]\npublic class User : Base<Item> {\n  public string? Name { get; } = null;\n  \
         List<User> Load(int id) => _db.Users.Find(id);\n}",
        &[
            ("Serializable", Attribute),
            ("class", Keyword),
            ("User", Type),
            ("Item", Type),
            ("string", Type),
            ("Name", Property),
            ("get", Keyword),
            ("null", Constant),
            ("User", Type),
            ("Load", Function),
            ("id", Variable),
            ("Users", Property),
            ("Find", Function),
        ],
    );
    check(
        Lang::CSharp,
        "x = @\"a \"\"b\"\"\n c\"; y = $\"{{d}} {e.F()}\"; #if\nz = '\\''; /// doc",
        &[
            ("\"\"", Escape),
            (" c\"", String),
            ("{{", Escape),
            ("e", Variable),
            ("F", Function),
            ("z", Variable),
            ("\\'", Escape),
            ("/// doc", DocComment),
        ],
    );
}

#[test]
fn powershell() {
    check(
        Lang::PowerShell,
        "<# a\n#> FUNCTION Get-Thing { Get-Item -Path \"$env:TEMP `\" $(b)\" | Where { $_.Size -gt 1 -and $true } }",
        &[
            ("#>", Comment),
            ("FUNCTION", Keyword),
            ("Get-Thing", Function),
            ("Get-Item", Function),
            ("-Path", Attribute),
            ("`\"", Escape),
            ("b", Variable),
            ("$_", SpecialVariable),
            ("Size", Property),
            ("-gt", Operator),
            ("$true", Constant),
        ],
    );
}

#[test]
fn languages_that_are_tables() {
    type Case = (Lang, &'static str, &'static [(&'static str, Kind)]);
    let cases: [Case; 16] = [
        (
            Lang::Cpp,
            "#include <map>\nauto s = R\"(a \"b\")\"; n = 1'000; p->run(); std::vector<int> v;",
            &[
                ("#include", Keyword),
                ("<map>", String),
                ("R\"(a \"b\")\"", String),
                ("1'000", Number),
                ("run", Function),
                ("vector", Type),
            ],
        ),
        (
            Lang::C,
            "struct node *next = NULL; /* a */ char c = 'x';",
            &[
                ("node", Type),
                ("NULL", Constant),
                ("/* a */", Comment),
                ("'x'", String),
            ],
        ),
        (
            Lang::Java,
            "@Override public String name() { return this.x; }",
            &[
                ("@Override", Attribute),
                ("String", Type),
                ("name", Function),
                ("this", SpecialVariable),
            ],
        ),
        (
            Lang::Kotlin,
            "fun String.go(): Int = \"$a ${b + 1}\" // c",
            &[
                ("go", Function),
                ("Int", Type),
                ("$a", Variable),
                ("1", Number),
                ("// c", Comment),
            ],
        ),
        (
            Lang::Swift,
            "let a = Text(\"b \\(c) \\n\")",
            &[("let", Keyword), ("Text", Type), ("c", Variable), ("\\n", Escape)],
        ),
        (
            Lang::Dart,
            "final a = 'it $b'; Widget build() => Text(r'\\');\nint c;",
            &[
                ("$b", Variable),
                ("build", Function),
                ("Text", Type),
                ("int", Type),
            ],
        ),
        (
            Lang::Ruby,
            "def self.find!(a) = where(id: :b, c: @d) # \"\nputs \"#{e}\"",
            &[
                ("find!", Function),
                ("id", Constant),
                (":b", Constant),
                ("@d", Property),
                ("# \"", Comment),
                ("e", Variable),
            ],
        ),
        (
            Lang::Lua,
            "--[[ a\n]] local b = [[c\nd]] -- e",
            &[
                ("]]", Comment),
                ("local", Keyword),
                ("d]]", String),
                ("-- e", Comment),
            ],
        ),
        (
            Lang::Batch,
            "@echo OFF\nrem a\n:start\nif %1==%PATH% goto start",
            &[
                ("OFF", Constant),
                ("rem a", Comment),
                (":start", Function),
                ("%1", Property),
                ("%PATH%", Property),
                ("goto", Keyword),
            ],
        ),
        (
            Lang::Dockerfile,
            "FROM a AS b\nRUN npm run build --x # c",
            &[
                ("AS", Keyword),
                ("run", Variable),
                ("--x", Attribute),
                ("# c", Comment),
            ],
        ),
        (
            Lang::Dockerfile,
            "from a as b\nonbuild run echo copy\nHEALTHCHECK CMD x",
            &[
                ("from", Keyword),
                ("as", Keyword),
                ("run", Keyword),
                ("copy", Variable),
                ("CMD", Keyword),
            ],
        ),
        (
            Lang::Terraform,
            "a = 1#b\nc = 2",
            &[("1", Number), ("#b", Comment), ("2", Number)],
        ),
        (
            Lang::Ruby,
            "x=1#b\ny=2",
            &[("1", Number), ("#b", Comment), ("2", Number)],
        ),
        (
            Lang::Dart,
            "a = r'\\' + 1; b = r'''c\nd\\''' + 2;",
            &[("1", Number), ("2", Number)],
        ),
        (
            Lang::Terraform,
            "resource \"a\" \"b\" { count = \"${var.c}\" }",
            &[
                ("resource", Keyword),
                ("count", Property),
                ("var", SpecialVariable),
                ("c", Property),
            ],
        ),
        (
            Lang::Diff,
            "--- a\n@@ -1 +1 @@\n-old\n+new\n same",
            &[
                ("--- a", Heading),
                ("-old", Tag),
                ("+new", String),
                (" same", Text),
            ],
        ),
    ];

    for (lang, text, expected) in cases {
        check(lang, text, expected);
    }
}

#[test]
fn block_comments_may_nest() {
    for lang in [Lang::Kotlin, Lang::Swift, Lang::Dart] {
        check(
            lang,
            "/* a /* b\n */ c */ 1 /** d */ 2 /**/ 3",
            &[
                (" */ c */", Comment),
                ("1", Number),
                ("/** d */", DocComment),
                ("2", Number),
                ("3", Number),
            ],
        );
    }

    check(Lang::Java, "/* a /* b */ 1", &[("1", Number)]);
}

#[test]
fn an_open_string_ends_with_its_line() {
    for lang in [
        Lang::C,
        Lang::CSharp,
        Lang::Java,
        Lang::Kotlin,
        Lang::Swift,
        Lang::Ruby,
    ] {
        check(
            lang,
            "a = \"b\nc = 1",
            &[("\"b", String), ("c", Variable), ("1", Number)],
        );
    }

    check(
        Lang::CSharp,
        "a = $\"b {c\nd = 1",
        &[("c", Variable), ("d", Variable), ("1", Number)],
    );
    check(Lang::C, "a = \"b\\\nc\" + d", &[("c\"", String), ("d", Variable)]);
}

#[test]
fn ruby_comment_marks_count_at_the_start_of_a_line() {
    check(
        Lang::Ruby,
        "a=begin\n1\nend\n=begin\nx =end\ny\n=end\n2",
        &[("begin", Keyword), ("1", Number), ("y", Comment), ("2", Number)],
    );
}

#[test]
fn detects_languages() {
    let cases = [
        ("a/b.TSX", "", Lang::Tsx),
        ("a.mts", "", Lang::TypeScript),
        ("a.cjs", "", Lang::JavaScript),
        ("x.blade.php", "", Lang::Php),
        ("composer.lock", "", Lang::Json),
        ("Dockerfile", "", Lang::Dockerfile),
        ("Makefile", "", Lang::Shell),
        (".gitignore", "", Lang::Shell),
        (".env.local", "", Lang::Toml),
        ("Cargo.lock", "", Lang::Toml),
        ("a.svg", "", Lang::Xml),
        ("a.less", "", Lang::Scss),
        ("Program.cs", "", Lang::CSharp),
        ("a.PS1", "", Lang::PowerShell),
        ("a.h", "", Lang::Cpp),
        ("Gemfile", "", Lang::Ruby),
        ("run", "#!/usr/bin/env -S python3.12 -u", Lang::Python),
        ("run", "#!/bin/bash", Lang::Shell),
        ("run", "hello", Lang::Plain),
        ("notes.txt", "", Lang::Plain),
    ];

    for (path, first_line, lang) in cases {
        assert_eq!(Lang::detect(Path::new(path), first_line), lang, "{path}");
    }
}

#[test]
fn equal_contexts_have_equal_states() {
    let mut highlighter = Highlighter::new(Lang::TypeScript);
    let mut spans = Vec::new();
    let mut line = |state, text| highlighter.line(state, text, &mut spans);

    let open = line(StateId(0), "/* a");
    assert_ne!(open, StateId(0));
    assert_eq!(line(open, "still"), open);
    assert_eq!(line(open, ""), open);
    assert_eq!(line(open, "*/"), StateId(0));

    let first = line(StateId(0), "function a() {");
    let inside = line(first, "  b();");
    assert_eq!(line(inside, "  c();"), inside);
    assert_eq!(line(first, "  other();"), inside);
    // A state of another file, or an old one, is no reason to panic.
    line(StateId(u32::MAX), "x");
}

#[test]
fn broken_files_do_not_grow_without_limit() {
    for (lang, line) in [
        (Lang::JavaScript, "{ ( [ `${"),
        (Lang::Jsx, "<a>{"),
        (Lang::Php, "<?php \"{$a"),
        (Lang::Rust, "{ ( /* /*"),
        (Lang::Shell, "$( \"$("),
        (Lang::Scss, "a { b {"),
    ] {
        let mut highlighter = Highlighter::new(lang);
        let mut spans = Vec::new();
        let mut state = StateId(0);

        for _ in 0..100_000 {
            state = highlighter.line(state, line, &mut spans);
            assert!(state.0 < 1 << 16, "{lang:?}");
        }
    }
}

/// Long lines of one opener again and again are where a look ahead becomes quadratic.
#[test]
fn long_lines_take_linear_time() {
    let start = std::time::Instant::now();
    let cases = [
        (Lang::JavaScript, "a=/b;"),
        (Lang::JavaScript, "a:(b,"),
        (Lang::TypeScript, "f<a,"),
        (Lang::TypeScript, "const a:b=("),
        (Lang::Jsx, "<a b={"),
        (Lang::Markdown, "*a "),
        (Lang::Markdown, "`` a"),
        (Lang::Markdown, "[a"),
        (Lang::Markdown, "[a](b"),
        (Lang::Markdown, "<a "),
        (Lang::Php, "<script><?= $a ?>"),
        (Lang::Php, "{{ $a"),
        (Lang::Vue, "<a :b=\"c\">{{ d }}"),
        (Lang::Html, "<script></script>"),
        (Lang::Scss, "a{b:c;"),
        (Lang::Scss, "a:#{"),
        (Lang::Python, "match a;"),
        (Lang::Rust, "'a '"),
        (Lang::Yaml, "{a: b, "),
        (Lang::Toml, "a = $b "),
        (Lang::Shell, "$(a "),
        (Lang::Json, "{\"a\":[1,"),
    ];

    for (lang, part) in cases {
        let line = part.repeat((1 << 20) / part.len());
        let mut spans = Vec::new();
        Highlighter::new(lang).line(StateId(0), &line, &mut spans);
        assert_covers(&line, &spans);
    }

    // One quadratic case alone would take minutes.
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

/// Shapes where each mark, anchor, number or region looked through the rest of the line.
#[test]
fn a_line_is_searched_only_once() {
    let cases = [
        (Lang::Markdown, "", "- ", "x"),
        (Lang::Markdown, "", " *", "x"),
        (Lang::Markdown, "", "<a ", ">"),
        (Lang::Markdown, "", "<a ` ", ">"),
        (Lang::Yaml, "", "*a ", ""),
        (Lang::Yaml, "", "[&a,", ""),
        (Lang::Css, "", "1-", ""),
        (Lang::Css, "a{b:", "1-", ""),
        (Lang::Php, "", "{{ a }} ?", ""),
        (Lang::Php, "", "<script></script>?", ""),
    ];

    for (lang, head, part, tail) in cases {
        let line = format!("{head}{}{tail}", part.repeat((2 << 20) / part.len()));
        let mut spans = Vec::new();
        let start = std::time::Instant::now();
        Highlighter::new(lang).line(StateId(0), &line, &mut spans);
        // Once for each takes many seconds; once takes milliseconds.
        assert!(
            start.elapsed().as_secs() < 3,
            "{lang:?} {part:?} {:?}",
            start.elapsed()
        );
        assert_covers(&line, &spans);
    }
}

#[test]
fn the_state_after_a_long_line_needs_no_spans() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/code/lang");

    // Lines of real files in a row, so that states with open comments and strings are met.
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let lang = Lang::detect(&path, "");
        let text = std::fs::read_to_string(&path).unwrap();
        let (mut full, mut short) = (Highlighter::new(lang), Highlighter::new(lang));
        let (mut a, mut b) = (StateId(0), StateId(0));
        let mut spans = Vec::new();

        for line in text.lines() {
            a = full.line(a, line, &mut spans);
            b = short.state_after(b, line);
            assert_eq!(a, b, "{}: {line}", path.display());
        }

        // The whole file as one line too: what starts a line is asked in the middle of it then.
        let line = text.replace('\n', " ");
        assert_eq!(
            full.line(StateId(0), &line, &mut spans),
            short.state_after(StateId(0), &line),
            "{}",
            path.display()
        );
    }

    let mut highlighter = Highlighter::new(Lang::TypeScript);
    let mut spans = Vec::new();
    let long = format!("{}/* open", "a;".repeat(1 << 20));
    let inside = highlighter.state_after(StateId(0), &long);
    assert_ne!(inside, StateId(0));
    assert_eq!(highlighter.line(inside, "*/", &mut spans), StateId(0));
}

/// Cuts, doubles and overwrites pieces of the samples; the seed is fixed, so a failure repeats.
#[test]
fn survives_broken_code() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/code/lang");
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    let texts: Vec<_> = files
        .iter()
        .map(|file| (Lang::detect(file, ""), std::fs::read_to_string(file).unwrap()))
        .collect();
    let noise = [
        "`",
        "${",
        "\"",
        "'",
        "/*",
        "*/",
        "{{",
        "}}",
        "<?php",
        "?>",
        "</script>",
        "é",
        "\\",
        "```",
        "\0",
        "<",
        "(",
        "𝄞",
    ];
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;

    let mut random = |limit: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % limit.max(1) as u64) as usize
    };

    for round in 0..3000 {
        let (lang, text) = &texts[round % texts.len()];
        let mut text = text.clone();

        for _ in 0..1 + random(8) {
            let start = text.floor_char_boundary(random(text.len()));
            let end = text
                .floor_char_boundary((start + random(60)).min(text.len()))
                .max(start);

            match random(3) {
                0 => text.replace_range(start..end, ""),
                1 => text.insert_str(start, noise[random(noise.len())]),
                _ => {
                    let piece = text[start..end].to_owned();
                    let at = text.floor_char_boundary(random(text.len()));
                    text.insert_str(at, &piece);
                }
            }
        }

        // Any lexer must take any text.
        let lang = if round % 4 == 0 {
            texts[random(texts.len())].0
        } else {
            *lang
        };
        pieces(lang, &text);
    }
}
