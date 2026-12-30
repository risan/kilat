//! The language of a file, from its name or its `#!` line.

use super::Lang;
use std::path::Path;

pub fn detect(path: &Path, first_line: &str) -> Lang {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();

    if let Some(lang) = by_name(&name) {
        return lang;
    }

    if let Some((_, extension)) = name.rsplit_once('.')
        && let Some(lang) = by_extension(extension)
    {
        return lang;
    }

    by_first_line(first_line)
}

fn by_name(name: &str) -> Option<Lang> {
    let lang = match name {
        "dockerfile" | "containerfile" => Lang::Dockerfile,
        "makefile" | "gnumakefile" | "justfile" | "procfile" => Lang::Shell,
        ".gitignore" | ".dockerignore" | ".npmignore" | ".prettierignore" | ".eslintignore" | ".ignore" => {
            Lang::Shell
        }
        ".bashrc" | ".bash_profile" | ".bash_aliases" | ".profile" | ".zshrc" | ".zshenv" | ".zprofile" => {
            Lang::Shell
        }
        "composer.lock" | "flake.lock" | "deno.lock" | ".prettierrc" | ".eslintrc" | ".babelrc"
        | ".swcrc" => Lang::Json,
        "cargo.lock" | "poetry.lock" | "uv.lock" | "pipfile" => Lang::Toml,
        ".editorconfig" | ".gitconfig" | ".gitmodules" | ".gitattributes" | ".npmrc" | ".env" => Lang::Toml,
        ".clang-format" | ".clangd" => Lang::Yaml,
        "go.mod" | "go.work" => Lang::Go,
        "artisan" => Lang::Php,
        _ if name.starts_with(".env.") => Lang::Toml,
        _ if name.starts_with("dockerfile.") => Lang::Dockerfile,
        "gemfile" | "rakefile" | "podfile" | "vagrantfile" => Lang::Ruby,
        _ => return None,
    };

    Some(lang)
}

fn by_extension(extension: &str) -> Option<Lang> {
    let lang = match extension {
        "js" | "mjs" | "cjs" | "es6" => Lang::JavaScript,
        "jsx" => Lang::Jsx,
        "ts" | "mts" | "cts" => Lang::TypeScript,
        "tsx" => Lang::Tsx,
        "php" | "phtml" | "php3" | "php4" | "php5" | "php7" | "php8" | "phps" => Lang::Php,
        "go" => Lang::Go,
        "rs" => Lang::Rust,
        "py" | "pyi" | "pyw" | "pyx" => Lang::Python,
        "html" | "htm" | "xhtml" | "hbs" | "ejs" | "njk" | "svelte" | "astro" => Lang::Html,
        "vue" => Lang::Vue,
        "css" | "pcss" | "postcss" => Lang::Css,
        "scss" | "sass" | "less" => Lang::Scss,
        "md" | "markdown" | "mdx" | "mdown" | "mkd" => Lang::Markdown,
        "json" | "jsonc" | "json5" | "jsonl" | "ndjson" | "geojson" | "webmanifest" | "map" | "ipynb" => {
            Lang::Json
        }
        "yaml" | "yml" => Lang::Yaml,
        "toml" | "ini" | "cfg" | "conf" | "properties" | "env" | "service" | "desktop" => Lang::Toml,
        "sh" | "bash" | "zsh" | "ksh" | "fish" | "mk" => Lang::Shell,
        "c" => Lang::C,
        "h" | "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" | "ino" | "m" | "mm" => Lang::Cpp,
        "cs" | "csx" => Lang::CSharp,
        "java" => Lang::Java,
        "kt" | "kts" => Lang::Kotlin,
        "swift" => Lang::Swift,
        "dart" => Lang::Dart,
        "rb" | "rake" | "gemspec" => Lang::Ruby,
        "lua" => Lang::Lua,
        "ps1" | "psm1" | "psd1" => Lang::PowerShell,
        "bat" | "cmd" => Lang::Batch,
        "dockerfile" => Lang::Dockerfile,
        "tf" | "tfvars" | "hcl" => Lang::Terraform,
        "diff" | "patch" => Lang::Diff,
        "sql" | "ddl" | "psql" => Lang::Sql,
        "xml" | "svg" | "xsd" | "xsl" | "xslt" | "xaml" | "csproj" | "vbproj" | "props" | "targets"
        | "plist" | "rss" | "atom" | "wsdl" | "resx" | "manifest" => Lang::Xml,
        _ => return None,
    };

    Some(lang)
}

/// `#!/usr/bin/env python3`, `<?php` and `<?xml` tell enough for a file without an extension.
fn by_first_line(first_line: &str) -> Lang {
    let line = first_line.trim_start_matches('\u{feff}').trim();

    if line.starts_with("<?xml") {
        return Lang::Xml;
    }

    if line.starts_with("<?php") {
        return Lang::Php;
    }

    if line.len() >= 14 && line.is_char_boundary(14) && line[..14].eq_ignore_ascii_case("<!doctype html") {
        return Lang::Html;
    }

    let Some(command) = line.strip_prefix("#!") else {
        return Lang::Plain;
    };

    // `env` may come with options: `#!/usr/bin/env -S deno run`.
    let program = command
        .split_whitespace()
        .map(|word| word.rsplit('/').next().unwrap_or(word))
        .find(|word| *word != "env" && !word.starts_with('-'))
        .unwrap_or_default();

    match program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.') {
        "sh" | "bash" | "zsh" | "dash" | "ksh" | "fish" => Lang::Shell,
        "node" | "nodejs" => Lang::JavaScript,
        "deno" | "bun" | "tsx" | "ts-node" => Lang::TypeScript,
        "python" | "pypy" => Lang::Python,
        "php" => Lang::Php,
        "ruby" => Lang::Ruby,
        "lua" => Lang::Lua,
        "pwsh" => Lang::PowerShell,
        _ => Lang::Plain,
    }
}

/// The language named by a Markdown fence or an attribute such as `lang="ts"`.
pub fn by_tag(tag: &str) -> Lang {
    let tag = tag.to_ascii_lowercase();

    match tag.as_str() {
        "javascript" | "node" => Lang::JavaScript,
        "typescript" => Lang::TypeScript,
        "golang" => Lang::Go,
        "rust" => Lang::Rust,
        "python" | "python3" => Lang::Python,
        "shell" | "console" | "shellsession" | "make" => Lang::Shell,
        "blade" => Lang::Php,
        "c++" => Lang::Cpp,
        "csharp" | "c#" => Lang::CSharp,
        "kotlin" => Lang::Kotlin,
        "ruby" => Lang::Ruby,
        "powershell" | "pwsh" => Lang::PowerShell,
        "terraform" => Lang::Terraform,
        // A fence inside a Markdown fence would need a second level of line rules.
        "md" | "markdown" | "mdx" => Lang::Plain,
        _ => by_extension(&tag).unwrap_or(Lang::Plain),
    }
}
