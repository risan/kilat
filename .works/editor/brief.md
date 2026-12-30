# Kilat, a native text editor for Windows
Goal: a text editor that starts and works faster than Zed and Sublime Text and uses less memory,
and that also opens CSV, Excel and Word files.
Risk: high (it writes the user's files; it reads untrusted documents)

## Criteria
- AC1 Highlights JS, TS, JSX/TSX, PHP, Go, Rust, Python, HTML, CSS, Vue, Markdown: `tests/syntax.rs`
- AC2 Searches a project with streamed results, honours .gitignore: search tests
- AC3 Ctrl+click and F12 go to the definition: `tests/definition.rs`
- AC4 Shows changed lines, the list of changed files and a side by side diff: git tests, screenshot
- AC5 Opens .csv, .xls and .xlsx as a grid, with the charts of .xlsx (the user left out those of old .xls files): `tests/sheet.rs`, screenshot
- AC6 Opens a CSV of 1 GB: first rows at once, memory does not grow with the file: measured
- AC7 Opens .docx with styles, lists, tables and images, and .doc as text: `tests/word.rs`, screenshot
- AC8 Starts faster and uses less memory than Zed and Sublime Text on this PC: measured
- AC9 A save never loses text: it writes a new file, then swaps it in; encoding and line endings
  stay: buffer tests

## Decisions
- Rust, plain Win32, DirectWrite glyphs drawn into a CPU frame buffer: no GPU device to start, so
  a faster start and less memory (agent)
- Hand-written line lexers, no tree-sitter: four bytes per line, any file size (agent)
- Go to definition without language servers: they cost hundreds of MB (agent)
- CSV can be edited and saved. Excel and Word files are read only (agent)
- Out of scope: extensions, AI, terminal, debugger, commit and staging, Excel formulas engine
