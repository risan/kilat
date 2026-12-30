# Kilat

A small, fast text editor for Windows. It also opens large CSV files, Excel and Word files.

- One program file of about 5 MB. No installer, no runtime, no extensions.
- Colours for JavaScript, TypeScript, React, Vue, PHP, Blade, Go, Rust, Python, HTML, CSS, SCSS,
  Markdown, JSON, YAML, TOML, SQL and shell scripts.
- Ctrl+click or F12 goes to the definition, without a language server.
- Search in a whole project, with regular expressions. `.gitignore` is respected.
- Changed lines in the margin, a list of changed files and a side by side diff. Needs `git`.
- CSV and TSV files of any size as a table. You can edit cells and save.
- Excel files (`.xlsx`, `.xlsm`, `.xls`) with formats and, except for `.xls`, charts. Word files
  (`.docx`, `.doc`). These are read-only.
- Projects inside WSL work well: open `\\wsl.localhost\Ubuntu\home\...`. The git inside WSL is used.

## Keys

| Keys | Action |
|---|---|
| Ctrl+P | Go to a file |
| Ctrl+Shift+P | All commands |
| Ctrl+Shift+F | Search in the project |
| Ctrl+click, F12 | Go to the definition. Alt+Left goes back |
| Ctrl+Shift+O | Go to a symbol in this file |
| Ctrl+Shift+G, Alt+D | Changed files, diff of this file |
| F7, Shift+F7 | Next and previous change |
| Ctrl+D | Select the next same word, with one more caret |
| Ctrl+K | Open a folder |

`kilat.exe [--new-window] [file or folder ...]` opens files from a terminal. A second start passes
the files to the window that is already open.

Settings are in `%APPDATA%\Kilat\settings.txt`. The environment variable `KILAT_DATA` sets another
folder. After a crash or a shutdown, unsaved text and the changed rows of tables are in the
folder `recovered` next to it.

## Build

You need Rust and the Visual Studio C++ build tools on Windows.

```
cargo build --release
```

From WSL, `scripts/cargo-win.sh build --release` runs the cargo of Windows.

## Tests

```
cargo test                 # the core, on Linux or Windows
cargo test --bin kilat     # drawing of tables and documents, on Windows
scripts/ui-test.sh         # from WSL: keys and clicks in the real program, without a window
```

`scripts/measure.ps1` measures the start time and the memory of any editor.

## How it is built

- `src/lib.rs`: the core without a user interface: text buffer, highlighting, definitions, search,
  git, CSV, Excel and Word.
- `src/main.rs`: the Windows program. It uses Win32 and DirectWrite and draws into memory, band by
  band. There is no GPU device, so it starts fast and needs little memory.
- `src/script.rs`: the script mode for the tests, only in builds with `--features script`.
