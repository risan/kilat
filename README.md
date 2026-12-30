# Kilat

A small, fast text editor for Windows. It also opens large CSV files, Excel and Word files.

[Homepage](https://kilat.risanb.com/) · [Download](https://github.com/risan/kilat/releases/latest/download/kilat.exe)

- One program file of about 5 MB. No installer, no runtime, no extensions.
- Colours for JavaScript, TypeScript, React, Vue, PHP, Blade, Go, Rust, Python, C, C++, C#, Java,
  Kotlin, Swift, Dart, Ruby, Lua, HTML, CSS, SCSS, Markdown, JSON, YAML, TOML, SQL, Terraform,
  Dockerfile, diffs, and scripts for the shell, PowerShell and cmd.
- Ctrl+click or F12 goes to the definition, without a language server.
- Search and replace in a whole project, with regular expressions and a filter for files.
  `.gitignore` is respected.
- Files and folders can be created, renamed and deleted in the side bar.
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
| Ctrl+Shift+F, Ctrl+Shift+H | Search and replace in the project |
| F4, Shift+F4 | Next and previous result |
| Ctrl+F, Ctrl+H | Find and replace in this file. Alt+L stays in the selection |
| Alt+C, Alt+W, Alt+R | In a search: match case, whole words, regular expression |
| Ctrl+click, F12 | Go to the definition. Alt+Left goes back |
| Ctrl+Shift+O | Go to a symbol in this file |
| Ctrl+Shift+G, Alt+D | Changed files, diff of this file |
| F7, Shift+F7 | Next and previous change |
| Ctrl+D | Select the next same word, with one more caret |
| Ctrl+Shift+L | Select all places of the word or the selected text |
| Shift+Alt+drag | Select a block of columns |
| Ctrl+L, Ctrl+J | Select the line, join lines |
| Ctrl+Enter, Ctrl+Shift+Enter | New line below or above |
| Ctrl+Shift+\\ | Go to the matching bracket |
| Ctrl+1 to Ctrl+9 | Go to a tab |
| Ctrl+K, Ctrl+R | Open a folder, open a recent one |

In the side bar, the arrow keys, Enter, F2 and Delete work on the selected row. The right mouse button
opens a menu on text, tabs and files. A click in the status bar changes the language, the line endings,
the encoding or the indentation.

`kilat.exe [--new-window] [file or folder ...]` opens files from a terminal, also as `file:line` or
`file:line:column`. A second start passes the files to the window that is already open.

Settings are in `%APPDATA%\Kilat\settings.txt`. "Open settings" in the list of commands opens the file,
and a change counts as soon as it is saved there. The environment variable `KILAT_DATA` sets another
folder. After a crash or a shutdown, unsaved text and the changed rows of tables are in the
folder `recovered` next to it.

## Updates

Once a day Kilat asks GitHub for the newest version. It sends nothing about you or your files.
`updates=0` in the settings switches this off. When there is a new version, the status bar shows it.
After a click and a yes, Kilat downloads it, checks its SHA-256 and replaces its own program file.
This needs a folder where you may write, so not `C:\Program Files`.

To publish a version, set it in `Cargo.toml` as three numbers and run `cargo check`, which also writes
it to `Cargo.lock`. Commit both files and push a tag such as `v0.2.0`. The workflow `release.yml`
tests, builds and publishes it. The update check works only while the releases are public.

## Speed

Measured with `scripts/measure.ps1` on one PC on 30 December 2026: a small project with one open file,
all processes of each program, second and later starts. Zed was still working in the background when
its memory was read.

| | Text visible | Private memory |
|---|---|---|
| Kilat | 59–63 ms | 3 MB |
| Sublime Text | 220–229 ms | 55–56 MB |
| Zed | 497–527 ms | 261–465 MB |

The first start after a while takes longer: 0.5 s, 1.3 s and 1.8 s.

| File in Kilat | Text visible | Private memory | Peak |
|---|---|---|---|
| CSV, 100 MB | 76 ms | 4 MB | 5 MB |
| CSV, 1 GB, with all rows counted | 56 ms | 5 MB | 7 MB |
| TypeScript, 43 MB | 73 ms | 48 MB | 131 MB |
| Excel, 150,000 rows, all loaded | 59 ms | 21 MB | 21 MB |
| Word, small | 74 ms | 3 MB | 3 MB |

## Limits

- Text files up to 128 MB can be edited. Larger ones open as a read-only list of lines.
- In CSV and TSV files, cells above 1 MB and rows above 4 MB cannot be edited.
- Files in UTF-16, also CSV and TSV, open only as text and only up to 128 MB.
- The search in a project skips files above 20 MB. It shows 1,000 results for each file and stops after
  about 20,000. Above these numbers, "Replace all" is not possible.
- Ctrl+Shift+L selects up to 10,000 places.
- The diff compares files up to 20 MB and 500,000 lines.
- Excel charts: column, bar, line, area, pie, doughnut, scatter and combinations. Other kinds show a
  message in their place. Pictures in Excel sheets are not shown.
- Definitions are searched in the project and its dependencies, not in the standard libraries.
  Links to folders outside the opened project are not followed.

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
- `src/update.rs`: the check for a new version and the update.
- `src/script.rs`: the script mode for the tests, only in builds with `--features script`.

## Homepage

The folder `site/public` is the homepage, without a build step. Each push to `main` that changes `site/`
publishes it to Cloudflare. `python3 -m http.server -d site/public` shows it on your own machine.

The firefly, the icon and the other 3D pictures are drawn by the code in `art`. To change them, you need
Node 20.11, and Python 3.9 with Pillow 8.2, or newer ones:

```
cd art
npm ci
npx playwright install chromium
npm run render       # draws all 82 pictures into art/out, in a few minutes
python3 pictures.py  # makes the icon and the files of the homepage from them
```

The second script overwrites the published files. Without a change in the code they look the same, but some
of their bytes differ. `npm run render logo` draws only the firefly, to look at it. The names and the poses of
all pictures are in `render.js`.

The fonts of the homepage have only the weights that it uses. They come from the full ones in `art/fonts`, with
[fonttools](https://github.com/fonttools/fonttools). The files are cached for a year, so a changed font needs a
new name:

```
fonttools varLib.instancer -o site/public/fonts/bricolage-700-750.woff2 art/fonts/bricolage.woff2 wght=700:750
fonttools varLib.instancer -o site/public/fonts/onest-400-700.woff2 art/fonts/onest.woff2 wght=400:700
fonttools varLib.instancer -o code.woff2 art/fonts/cascadia.woff2 wght=400
pyftsubset code.woff2 --unicodes=20-7E,A0,2013,2014,2018-201D,2026 --layout-features='*' --flavor=woff2 \
  --output-file=site/public/fonts/cascadia-400.woff2
```

## Licence

[MIT](LICENSE)
