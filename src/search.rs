//! Project-wide search, the file list and fuzzy matching.

use crate::buffer::{self, Buffer, Edit};
use crate::files::{self, Expect, Stamp, wsl_path};
use crate::git;
use crop::Rope;
use ignore::overrides::{Override, OverrideBuilder};
use ignore::{WalkBuilder, WalkState};
use regex::bytes::{Regex, RegexBuilder};
use regex_syntax::hir::{Hir, HirKind};
use std::collections::HashMap;
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::sync_channel;

const MAX_FILE: u64 = 20 << 20;
pub const MAX_MATCHES: usize = 20_000;
const MAX_IN_FILE: usize = 1000;
pub const MAX_FILES: usize = 500_000;
const MAX_PATTERN: usize = 20 << 20;
/// The most text after a replacement.
const MAX_REPLACED: usize = 256 << 20;
/// With more matches than this, a replacement becomes one large edit. Many small ones need far more
/// memory than the text.
const MANY_EDITS: usize = 20_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SearchOption {
    Case,
    Word,
    Regex,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub case: bool,
    pub word: bool,
    pub regex: bool,
    /// Patterns for the files to search, such as `*.ts, src, !dist`. Empty for all files.
    pub files: String,
}

impl Query {
    pub fn toggle(&mut self, option: SearchOption) {
        let flag = match option {
            SearchOption::Case => &mut self.case,
            SearchOption::Word => &mut self.word,
            SearchOption::Regex => &mut self.regex,
        };
        *flag = !*flag;
    }

    /// Tells which files fit `files`.
    fn filter(&self, root: &Path) -> Result<Override, ignore::Error> {
        let mut patterns: Vec<&str> = self
            .files
            .split(',')
            .map(str::trim)
            .filter(|p| !p.trim_start_matches('!').is_empty())
            .collect();
        // The last one that fits decides, so a file that is left out stays out.
        patterns.sort_by_key(|p| p.starts_with('!'));
        let mut builder = OverrideBuilder::new(root);
        builder.case_insensitive(true)?;

        for pattern in patterns {
            let pattern = pattern.replace('\\', "/");
            let (not, name) = match pattern.strip_prefix('!') {
                Some(name) => ("!", name),
                None => ("", pattern.as_str()),
            };
            let name = name.trim_start_matches("./").trim_end_matches('/');

            if name.is_empty() {
                return Err(ignore::Error::Glob {
                    glob: Some(pattern.clone()),
                    err: "it names no file".to_owned(),
                });
            }

            // At the start of a line it would be a comment.
            let name = &name.replace('#', "\\#");
            builder.add(&format!("{not}{name}"))?;
            // A folder stands for everything in it, and without a slash it may be anywhere.
            let anywhere = if name.contains('/') { "" } else { "**/" };
            builder.add(&format!("{not}{anywhere}{name}/**"))?;
        }

        builder.build()
    }

    pub fn pattern(&self) -> String {
        let text = if self.regex {
            self.text.clone()
        } else {
            regex::escape(&self.text)
        };
        let text = if self.word {
            format!(r"\b(?:{text})\b")
        } else {
            text
        };

        // R: a line may end with \r\n too.
        format!("(?mR){}{text}", if self.case { "" } else { "(?i)" })
    }

    /// A text that every line with a match contains, in upper or lower case. Empty when there is
    /// no such text.
    fn needle(&self) -> String {
        fn longest(part: &Hir) -> String {
            match part.kind() {
                HirKind::Literal(literal) => String::from_utf8_lossy(&literal.0)
                    // Upper and lower case of other letters is up to the settings of the system.
                    .split(|c: char| !c.is_ascii_graphic() && c != ' ')
                    .max_by_key(|t| t.len())
                    .unwrap_or("")
                    .to_owned(),
                HirKind::Capture(capture) => longest(&capture.sub),
                HirKind::Repetition(r) if r.min > 0 => longest(&r.sub),
                HirKind::Concat(parts) => parts
                    .iter()
                    .map(longest)
                    .max_by_key(String::len)
                    .unwrap_or_default(),
                _ => String::new(),
            }
        }

        let text = if self.regex {
            self.text.clone()
        } else {
            regex::escape(&self.text)
        };

        regex_syntax::parse(&text)
            .map(|hir| longest(&hir))
            .unwrap_or_default()
    }

    fn compile(&self) -> Result<Regex, regex::Error> {
        RegexBuilder::new(&self.pattern()).size_limit(MAX_PATTERN).build()
    }

    /// The pattern for text in memory.
    pub fn compile_for_text(&self) -> Result<regex::Regex, regex::Error> {
        regex::RegexBuilder::new(&self.pattern())
            .size_limit(MAX_PATTERN)
            .build()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    /// Zero-based line and the byte range from its start, in the text as the editor shows it. The
    /// range of a match over several lines goes beyond the end of the line.
    pub line: usize,
    pub range: Range<usize>,
    /// Part of the line, and where the match is in it.
    pub preview: String,
    pub in_preview: Range<usize>,
}

#[derive(Clone, Debug)]
pub struct FileMatches {
    pub path: PathBuf,
    pub matches: Vec<Match>,
    /// There are more matches than `matches` holds.
    pub cut: bool,
    /// Tells whether the text is still the one that was searched.
    print: u64,
}

fn fingerprint(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);

    hasher.finish()
}

fn walker(root: &Path) -> WalkBuilder {
    let mut builder = WalkBuilder::new(root);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    builder
        .hidden(false)
        .require_git(false)
        .filter_entry(|e| e.file_name() != ".git")
        .threads(threads.clamp(2, 12));

    builder
}

/// All files below `root` that git does not ignore, relative to it and sorted.
pub fn list_files(root: &Path, cancel: &AtomicBool) -> Vec<String> {
    if wsl_path(root).is_some()
        && let Some((0, output)) = git::run(root, &["ls-files", "-z", "-co", "--exclude-standard"])
    {
        // A path that ends with a slash is a repository inside this one.
        let mut files: Vec<String> = wsl_paths(&output)
            .filter(|p| !p.ends_with('/'))
            .take(MAX_FILES)
            .map(str::to_owned)
            .collect();
        files.sort_unstable();
        files.dedup();

        return files;
    }

    let files = Mutex::new(Vec::new());

    walker(root).build_parallel().run(|| {
        let files = &files;
        let mut batch = Batch {
            items: Vec::new(),
            into: files,
        };

        Box::new(move |entry| {
            if cancel.load(Ordering::Relaxed) || batch.is_full() {
                return WalkState::Quit;
            }

            if let Ok(entry) = entry
                && entry.file_type().is_some_and(|t| t.is_file())
                && let Some(path) = entry.path().strip_prefix(root).ok().and_then(Path::to_str)
            {
                batch.push(path.replace('\\', "/"));
            }

            WalkState::Continue
        })
    });

    let mut files = files.into_inner().unwrap();
    files.sort_unstable();
    files.shrink_to_fit();

    files
}

/// Collects names per thread, so that the threads rarely wait for each other.
struct Batch<'a> {
    items: Vec<String>,
    into: &'a Mutex<Vec<String>>,
}

impl Batch<'_> {
    fn push(&mut self, item: String) {
        self.items.push(item);

        if self.items.len() >= 256 {
            self.flush();
        }
    }

    fn flush(&mut self) {
        self.into.lock().unwrap().append(&mut self.items);
    }

    fn is_full(&self) -> bool {
        self.items.is_empty() && self.into.lock().unwrap().len() > MAX_FILES
    }
}

impl Drop for Batch<'_> {
    fn drop(&mut self) {
        self.flush();
    }
}

/// Searches all files below `root`. `found` gets each file with its matches, from several threads.
/// `open` has the texts that the editor shows, which count instead of the files.
/// Returns an error text for a wrong regular expression.
pub fn search(
    root: &Path,
    query: &Query,
    open: &HashMap<PathBuf, Rope>,
    cancel: &AtomicBool,
    found: &(dyn Fn(FileMatches) + Sync),
) -> Result<(), String> {
    let pattern = query
        .compile()
        .map_err(|_| "This is not a valid pattern.".to_owned())?;
    let filter = query
        .filter(root)
        .map_err(|_| "The file filter is not valid.".to_owned())?;
    let total = AtomicUsize::new(0);
    let done = || cancel.load(Ordering::Relaxed) || total.load(Ordering::Relaxed) >= MAX_MATCHES;
    let check = |path: &Path, bytes: &mut Vec<u8>, pattern: &Regex| {
        if filter.matched(path, false).is_ignore() {
            return;
        }

        match open.get(path) {
            Some(text) if text.byte_len() as u64 > MAX_FILE => return,
            Some(text) => {
                bytes.clear();
                text.chunks()
                    .for_each(|part| bytes.extend_from_slice(part.as_bytes()));
            }
            None if read(path, bytes) => {}
            None => return,
        }

        let (matches, cut) = search_bytes(pattern, bytes);

        if !matches.is_empty() {
            total.fetch_add(matches.len(), Ordering::Relaxed);
            found(FileMatches {
                path: path.to_owned(),
                matches,
                cut,
                print: fingerprint(bytes),
            });
        }
    };

    if wsl_path(root).is_some_and(|_| cfg!(windows)) {
        // Before the threads start: while the user types, all but the last search are cancelled.
        let _turn = WSL_TURN.lock().unwrap();
        let (sender, files) = sync_channel::<PathBuf>(1024);
        let files = Mutex::new(files);
        let answer = std::thread::scope(|scope| {
            // Reading over the WSL share is mostly waiting.
            let started = (0..16)
                .filter(|_| {
                    let work = || {
                        let mut bytes = Vec::new();

                        while let Some(path) = { files.lock().unwrap().recv().ok() } {
                            if !done() {
                                check(&path, &mut bytes, &pattern);
                            }
                        }
                    };

                    std::thread::Builder::new().spawn_scoped(scope, work).is_ok()
                })
                .count();

            if started == 0 {
                return Files::None;
            }

            let answer = stream_wsl_files(root, &query.needle(), true, &done, |path| {
                if !open.contains_key(&path) {
                    let _ = sender.send(path);
                }
            });
            drop(sender);

            answer
        });

        if !matches!(answer, Files::None) {
            // Git looked into the files, which may not have the text that is open.
            let mut bytes = Vec::new();

            for path in open_files(root, open).take_while(|_| !done()) {
                check(&path, &mut bytes, &pattern);
            }
        }

        match answer {
            Files::All => return Ok(()),
            Files::Some => {
                return Err(
                    "WSL stopped answering, so some results may be missing. Search again.".to_owned(),
                );
            }
            // Then all files are read from here.
            Files::None => {}
        }
    }

    walker(root).build_parallel().run(|| {
        let pattern = pattern.clone();
        let (done, check) = (&done, &check);
        let mut bytes = Vec::new();

        Box::new(move |entry| {
            if done() {
                return WalkState::Quit;
            }

            if let Ok(entry) = entry
                && entry.file_type().is_some_and(|t| t.is_file())
            {
                check(entry.path(), &mut bytes, &pattern);
            }

            WalkState::Continue
        })
    });

    Ok(())
}

/// The open files below `root` that git does not ignore. It reads only the folders around them.
fn open_files(root: &Path, open: &HashMap<PathBuf, Rope>) -> impl Iterator<Item = PathBuf> {
    let paths: Vec<PathBuf> = open.keys().filter(|p| p.starts_with(root)).cloned().collect();

    walker(root)
        .max_depth(if paths.is_empty() { Some(0) } else { None })
        .filter_entry(move |entry| {
            entry.file_name() != ".git" && paths.iter().any(|p| p.starts_with(entry.path()))
        })
        .build()
        .flatten()
        .filter(|entry| entry.file_type().is_some_and(|t| t.is_file()))
        .map(|entry| entry.into_path())
}

/// One search in WSL at a time.
static WSL_TURN: Mutex<()> = Mutex::new(());

/// What git in WSL told about the files with a text.
enum Files {
    All,
    /// It stopped after some of them.
    Some,
    None,
}

/// The files in a WSL folder that contain a text, in upper or lower case. None when the folder is
/// not in WSL or git there gives no complete answer; then the caller has to read all files itself.
pub(crate) fn wsl_files_with(
    root: &Path,
    text: &str,
    skip_ignored: bool,
    cancel: &AtomicBool,
) -> Option<Vec<PathBuf>> {
    let _turn = WSL_TURN.lock().unwrap();
    let mut files = Vec::new();
    let stop = || cancel.load(Ordering::Relaxed);
    let answer = stream_wsl_files(root, text, skip_ignored, &stop, |path| {
        if files.len() < MAX_FILES {
            files.push(path);
        }
    });

    matches!(answer, Files::All).then_some(files)
}

/// The same, but `found` gets each file as soon as git reports it. The caller has `WSL_TURN`.
fn stream_wsl_files(
    root: &Path,
    text: &str,
    skip_ignored: bool,
    stop: &dyn Fn() -> bool,
    mut found: impl FnMut(PathBuf),
) -> Files {
    if wsl_path(root).is_none() || cfg!(not(windows)) {
        return Files::None;
    }

    if stop() {
        return Files::All;
    }

    let mut options = vec!["grep", "--no-index", "-a", "-l", "-z", "-i"];

    if skip_ignored {
        options.push("--exclude-standard");
    }

    options.extend(["-F", "-e", text]);
    // UTF-16 files have the text in other bytes, so all files with their first two bytes count.
    let utf16 = r#"-e "$(printf '\377\376')" -e "$(printf '\376\377')""#;
    let mut rest = Vec::new();
    let mut any = false;
    let code = git::stream_in_wsl(root, &options, utf16, stop, |bytes| {
        rest.extend_from_slice(bytes);

        if let Some(end) = memchr::memrchr(0, &rest) {
            for path in wsl_paths(&rest[..end]) {
                any = true;
                found(git::join(root, path));
            }

            rest.drain(..=end);
        }
    });

    match code {
        // 1 means that nothing was found.
        Some(0 | 1) => Files::All,
        // A higher code comes with the files that git could read. The others are closed to Kilat too.
        Some(_) if any => Files::All,
        None if stop() => Files::All,
        None if any => Files::Some,
        _ => Files::None,
    }
}

/// Runs work on all paths in several threads. `worker` makes the function for each thread.
pub(crate) fn for_each_path<F: FnMut(&Path)>(paths: &[PathBuf], worker: impl Fn() -> F + Sync) {
    let next = AtomicUsize::new(0);
    let run = || {
        let mut work = worker();

        while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
            work(path);
        }
    };
    std::thread::scope(|scope| {
        // Reading over the WSL share is mostly waiting.
        for _ in 1..paths.len().min(16) {
            // This thread does the work too, so it is no problem when another one does not start.
            let _ = std::thread::Builder::new().spawn_scoped(scope, run);
        }

        run();
    });
}

fn wsl_paths(output: &[u8]) -> impl Iterator<Item = &str> {
    output
        .split(|b| *b == 0)
        .filter_map(|p| str::from_utf8(p).ok())
        // A name with a backslash means something else to Windows.
        .filter(|p| !p.is_empty() && !p.contains('\\'))
}

/// The matches inside of a part of the text. The pattern sees the text around that part too.
pub fn find_in<'a>(
    pattern: &'a regex::Regex,
    text: &'a str,
    within: Range<usize>,
) -> impl Iterator<Item = Range<usize>> + 'a {
    let mut at = within.start;

    std::iter::from_fn(move || {
        loop {
            let found = pattern.find_at(text, at)?.range();

            if found.end > within.end {
                return None;
            }

            if found.is_empty() {
                at = found.end + text[found.end..].chars().next()?.len_utf8();
                continue;
            }

            at = found.end;

            return Some(found);
        }
    })
}

/// Makes the new text for each match of a pattern.
pub struct Replacer {
    pub pattern: regex::Regex,
    pub with: String,
    /// `$1` and `\n` in the new text have their meaning, for a regular expression.
    pub expand: bool,
}

impl Replacer {
    /// The edits for all matches in a part of the text, and the number of matches. None when the text
    /// would become too large.
    pub fn edits(&self, text: &str, eol: &str, within: Range<usize>) -> Option<(Vec<Edit>, usize)> {
        let with = if self.expand {
            unescape(&self.with).replace('\n', eol)
        } else {
            self.with.clone()
        };
        let groups = if self.expand { with.matches('$').count() } else { 0 };
        let mut edits: Vec<Edit> = Vec::new();
        let mut count = 0;
        let mut size = text.len();

        for range in find_in(&self.pattern, text, within) {
            // The most that the new text can be, before it takes any memory.
            if size - range.len() + with.len() + groups * range.len() > MAX_REPLACED {
                return None;
            }

            let mut new = String::new();

            if self.expand {
                self.pattern
                    .captures_at(text, range.start)?
                    .expand(&with, &mut new);
            } else {
                new.push_str(&with);
            }

            size = size - range.len() + new.len();
            count += 1;

            if edits.len() == MANY_EDITS {
                edits = vec![join_edits(&edits, text)];
            }

            match edits.as_mut_slice() {
                [all] if count > MANY_EDITS => {
                    all.text.push_str(&text[all.range.end..range.start]);
                    all.text.push_str(&new);
                    all.range.end = range.end;
                }
                _ => edits.push(Edit { range, text: new }),
            }
        }

        Some((edits, count))
    }
}

/// One edit that does the same as all of them.
fn join_edits(edits: &[Edit], text: &str) -> Edit {
    let mut all = Edit {
        range: edits[0].range.start..edits[0].range.start,
        text: String::new(),
    };

    for edit in edits {
        all.text.push_str(&text[all.range.end..edit.range.start]);
        all.text.push_str(&edit.text);
        all.range.end = edit.range.end;
    }

    all
}

/// A replacement in many files. It changes exactly the matches that a search has shown.
pub struct Plan {
    replacer: Replacer,
    pub files: Vec<FileMatches>,
}

impl Plan {
    /// None when the pattern does not work for a replacement.
    pub fn new(query: &Query, with: String, files: Vec<FileMatches>) -> Option<Self> {
        Some(Self {
            replacer: Replacer {
                pattern: query.compile_for_text().ok()?,
                with,
                expand: query.regex,
            },
            files,
        })
    }

    pub fn edits(&self, text: &str, eol: &str, shown: &FileMatches) -> io::Result<Vec<Edit>> {
        if shown.cut || fingerprint(text.as_bytes()) != shown.print {
            return Err(io::Error::other("The file changed after the search."));
        }

        match self.replacer.edits(text, eol, 0..text.len()) {
            Some((edits, count)) if count == shown.matches.len() => Ok(edits),
            _ => Err(io::Error::other("The file is too large.")),
        }
    }

    pub fn replace_in_file(&self, shown: &FileMatches) -> io::Result<()> {
        let file = File::open(&shown.path)?;
        let stamp = Stamp::from_metadata(&file.metadata()?);
        let bytes = files::read_limited(file, MAX_FILE)?;
        let bytes = bytes.ok_or_else(|| io::Error::other("The file is too large."))?;
        let (mut buffer, _) = Buffer::from_bytes(&bytes, &shown.path)
            .ok_or_else(|| io::Error::other("This is not a text file."))?;
        let edits = self.edits(&buffer.text(), buffer.eol, shown)?;
        buffer.apply_around(edits);
        buffer.save(&shown.path, Expect::Version(stamp), false)?;

        Ok(())
    }
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();

    while let Some(c) = chars.next() {
        match (c, chars.as_str().chars().next()) {
            ('\\', Some(next @ ('n' | 't' | '\\'))) => {
                chars.next();
                out.push(match next {
                    'n' => '\n',
                    't' => '\t',
                    _ => '\\',
                });
            }
            _ => out.push(c),
        }
    }

    out
}

/// Reads a text file into `bytes`. False for binary files and files that are too large.
fn read(path: &Path, bytes: &mut Vec<u8>) -> bool {
    bytes.clear();

    let Ok(mut file) = File::open(path) else {
        return false;
    };

    // The first part tells whether the rest is worth reading.
    if (&mut file).take(8192).read_to_end(bytes).is_err() {
        return false;
    }

    let has_bom = [&b"\xFF\xFE"[..], b"\xFE\xFF", b"\xEF\xBB\xBF"]
        .iter()
        .any(|bom| bytes.starts_with(bom));

    if !has_bom && memchr::memchr(0, bytes).is_some() {
        return false;
    }

    let more = bytes.len() == 8192;

    if more
        && (file.metadata().is_ok_and(|m| m.len() > MAX_FILE)
            // The file may grow meanwhile.
            || file.take(MAX_FILE).read_to_end(bytes).is_err()
            || bytes.len() as u64 > MAX_FILE)
    {
        return false;
    }

    // The places of the matches count in the text that the editor shows.
    if has_bom || str::from_utf8(bytes).is_err() {
        let Some((text, _, _)) = buffer::decode(bytes) else {
            return false;
        };

        *bytes = text.into_bytes();
    }

    true
}

/// All matches, and whether there are more.
fn search_bytes(pattern: &Regex, bytes: &[u8]) -> (Vec<Match>, bool) {
    let mut matches = Vec::new();
    let mut line = 0;
    let mut counted = 0;
    // The line of the last match: a long line can have many.
    let (mut start, mut end) = (0, None);

    for found in pattern.find_iter(bytes) {
        if found.is_empty() {
            continue;
        }

        if matches.len() == MAX_IN_FILE {
            return (matches, true);
        }

        line += memchr::memchr_iter(b'\n', &bytes[counted..found.start()]).count();
        counted = found.start();

        if end.is_none_or(|end| found.start() > end) {
            start = memchr::memrchr(b'\n', &bytes[..found.start()]).map_or(0, |i| i + 1);
            end = Some(memchr::memchr(b'\n', &bytes[start..]).map_or(bytes.len(), |i| start + i));
        }

        let end = end.unwrap_or(bytes.len());
        let range = found.start() - start..found.end() - start;
        let (preview, in_preview) = preview(&bytes[start..end], range.start..range.end.min(end - start));
        matches.push(Match {
            line,
            range,
            preview,
            in_preview,
        });
    }

    (matches, false)
}

/// Cuts a line to the part around the match, without the indentation.
fn preview(line: &[u8], range: Range<usize>) -> (String, Range<usize>) {
    let indent = line
        .iter()
        .take(1000)
        .take_while(|b| b.is_ascii_whitespace())
        .count()
        .min(range.start);
    let mut from = if range.start - indent > 60 {
        range.start - 40
    } else {
        indent
    };

    while from > 0 && line.get(from).is_some_and(|b| b & 0xC0 == 0x80) {
        from -= 1;
    }

    let to = line.len().min(from + 300).max(range.end.min(from + 400));
    let before = String::from_utf8_lossy(&line[from..range.start]);
    let hit = String::from_utf8_lossy(&line[range.start..range.end.min(to)]);
    let after = String::from_utf8_lossy(&line[range.end.min(to)..to]);
    let text = format!("{before}{hit}{after}").trim_end().to_owned();
    let place = |at: usize| at.min(text.len());
    let at = place(before.len())..place(before.len() + hit.len());

    (text, at)
}

/// Splits `name:line:column`, with a line and a column that count from 1. Both are optional.
pub fn split_place(text: &str) -> (&str, Option<(usize, usize)>) {
    let number = |text: &str| text.parse::<usize>().ok().filter(|n| *n > 0);
    let Some((rest, last)) = text.trim().rsplit_once(':') else {
        return (text, None);
    };

    let Some(last) = number(last) else {
        // Still being typed: `name:`.
        return (if last.is_empty() { rest } else { text }, None);
    };

    match rest.rsplit_once(':').map(|(name, line)| (name, number(line))) {
        Some((name, Some(line))) => (name, Some((line, last))),
        _ => (rest, Some((last, 1))),
    }
}

/// Scores how well `query` fits `text`, where the letters must appear in order. Higher is better.
/// `query` must be lowercase. `positions` receives the matched bytes.
pub fn fuzzy(query: &str, text: &str, positions: &mut Vec<u32>) -> Option<i32> {
    positions.clear();
    let name = text.rfind('/').map_or(0, |i| i + 1);
    let fold = |c: char| c.to_lowercase().next().unwrap_or(c);

    // A plain hit in the file name beats everything else.
    if text.is_ascii()
        && let Some(at) = find_ignore_case(&text.as_bytes()[name..], query.as_bytes())
    {
        let at = name + at;
        positions.extend((at..at + query.len()).map(|i| i as u32));
        let start = at == name;
        let whole = start && matches!(text.as_bytes().get(at + query.len()), None | Some(b'.'));

        return Some(2000 + start as i32 * 500 + whole as i32 * 500 - text.len() as i32);
    }

    // Match from the end, so that the file name counts first.
    let mut wanted = query.chars().rev().filter(|c| !c.is_whitespace()).peekable();
    let mut score = 0;
    let mut last = usize::MAX;
    let mut chars = text.char_indices().rev().peekable();

    while let Some((at, c)) = chars.next() {
        let Some(&w) = wanted.peek() else {
            break;
        };

        let hit = fold(c) == w || (c == '/' && w == '\\');

        if hit {
            wanted.next();
            positions.push(at as u32);
            let previous = chars.peek().map(|(_, p)| *p);
            let boundary =
                previous.is_none_or(|p| !p.is_alphanumeric() || (p.is_lowercase() && c.is_uppercase()));
            score += 10 + boundary as i32 * 15 + (at >= name) as i32 * 10;

            if last != usize::MAX && at + c.len_utf8() == last {
                score += 15;
            }

            last = at;
        }
    }

    if wanted.peek().is_some() {
        return None;
    }

    positions.reverse();

    Some(score - text.len() as i32 / 4)
}

fn find_ignore_case(text: &[u8], query: &[u8]) -> Option<usize> {
    text.windows(query.len().max(1))
        .position(|w| w.eq_ignore_ascii_case(query))
}

/// The best `limit` items for the query, best first, with the matched bytes of each.
pub fn rank<'a>(query: &str, items: impl Iterator<Item = &'a str>, limit: usize) -> Vec<(usize, Vec<u32>)> {
    let query = query.trim().to_lowercase();
    let mut positions = Vec::new();

    if query.is_empty() {
        return items
            .enumerate()
            .take(limit)
            .map(|(i, _)| (i, Vec::new()))
            .collect();
    }

    let mut hits: Vec<(i32, usize)> = Vec::new();
    let mut texts = Vec::new();

    for (i, item) in items.enumerate() {
        if let Some(score) = fuzzy(&query, item, &mut positions) {
            hits.push((-score, i));
            texts.push((i, item));
        }
    }

    if hits.len() > limit {
        hits.select_nth_unstable(limit);
        hits.truncate(limit);
    }

    hits.sort_unstable();

    hits.into_iter()
        .map(|(_, i)| {
            let at = texts.binary_search_by_key(&i, |t| t.0).unwrap();
            fuzzy(&query, texts[at].1, &mut positions);

            (i, positions.clone())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_path_is_visited_once() {
        let paths: Vec<PathBuf> = (0..100).map(|i| i.to_string().into()).collect();
        let seen = Mutex::new(Vec::new());
        for_each_path(&paths, || {
            |path: &Path| seen.lock().unwrap().push(path.to_owned())
        });
        let mut seen = seen.into_inner().unwrap();
        seen.sort_by_key(|p| p.to_str().unwrap().parse::<u32>().unwrap());
        assert_eq!(seen, paths);
    }

    #[test]
    fn the_needle_is_in_every_match() {
        let needle = |text: &str, regex| {
            Query {
                text: text.into(),
                regex,
                ..Default::default()
            }
            .needle()
        };
        assert_eq!(needle("a.b (c)", false), "a.b (c)");
        assert_eq!(needle(r"fn\s+(find_\w+)", true), "find_");
        assert_eq!(needle("(?:abc)+x?", true), "abc");
        assert_eq!(needle("abc|d", true), "");
        assert_eq!(needle("(abcd)*ef", true), "ef");
        assert_eq!(needle("one\\ntwo2", true), "two2");
        assert_eq!(needle("caf\u{e9}s", false), "caf");
        assert_eq!(needle("(", true), "");
    }

    use super::*;

    fn project(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kilat-search-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/deep")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules")).unwrap();
        std::fs::write(dir.join(".gitignore"), "node_modules\n").unwrap();
        std::fs::write(dir.join("node_modules/x.js"), "needle").unwrap();
        std::fs::write(dir.join("src/a.js"), "one\n  const Needle = 'needle';\n").unwrap();
        std::fs::write(dir.join("src/deep/b.js"), "needles").unwrap();
        std::fs::write(dir.join("src/image.bin"), b"needle\0").unwrap();

        dir
    }

    fn run(dir: &Path, query: Query) -> Vec<(String, usize, Range<usize>)> {
        let found = Mutex::new(Vec::new());
        search(dir, &query, &HashMap::new(), &AtomicBool::new(false), &|file| {
            let name = file.path.file_name().unwrap().to_str().unwrap().to_owned();
            found
                .lock()
                .unwrap()
                .extend(file.matches.into_iter().map(|m| (name.clone(), m.line, m.range)));
        })
        .unwrap();
        let mut found = found.into_inner().unwrap();
        found.sort_by_key(|f| (f.0.clone(), f.1, f.2.start));

        found
    }

    #[test]
    fn search_skips_ignored_and_binary_files() {
        let dir = project("text");
        let query = Query {
            text: "needle".into(),
            ..Default::default()
        };
        let a = "a.js".to_owned();
        assert_eq!(
            run(&dir, query.clone()),
            [
                (a.clone(), 1, 8..14),
                (a.clone(), 1, 18..24),
                ("b.js".into(), 0, 0..6)
            ]
        );
        assert_eq!(
            run(
                &dir,
                Query {
                    case: true,
                    word: true,
                    ..query
                }
            ),
            [(a, 1, 18..24)]
        );
        let regex = Query {
            text: r"^one$".into(),
            regex: true,
            ..Default::default()
        };
        assert_eq!(run(&dir, regex).len(), 1);
        assert_eq!(
            list_files(&dir, &AtomicBool::new(false)),
            [".gitignore", "src/a.js", "src/deep/b.js", "src/image.bin"]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_filter_picks_the_files() {
        let dir = project("filter");
        std::fs::create_dir_all(dir.join("src/dist")).unwrap();
        std::fs::write(dir.join("src/dist/c.js"), "needle").unwrap();
        std::fs::write(dir.join("d.TS"), "needle").unwrap();
        let names = |files: &str| {
            let query = Query {
                text: "needle".into(),
                files: files.into(),
                ..Default::default()
            };
            let mut names: Vec<_> = run(&dir, query).into_iter().map(|f| f.0).collect();
            names.dedup();

            names.join(" ")
        };
        assert_eq!(names(" "), "a.js b.js c.js d.TS");
        // An ignored folder stays ignored.
        assert_eq!(names("*.js"), "a.js b.js c.js");
        assert_eq!(names("*.ts,"), "d.TS");
        assert_eq!(names("!dist, src"), "a.js b.js");
        assert_eq!(names("src/deep/, d.ts"), "b.js d.TS");
        assert_eq!(names("deep"), "b.js");
        assert_eq!(names("!*.js"), "d.TS");
        // It is no comment, which would lift the filter.
        assert_eq!(names("#notes"), "");
        assert_eq!(names("!#notes, *.ts"), "d.TS");

        for files in ["{a", "/", "src, ./"] {
            let wrong = Query {
                files: files.into(),
                ..Default::default()
            };
            assert!(search(&dir, &wrong, &HashMap::new(), &AtomicBool::new(false), &|_| ()).is_err());
        }

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn replaces_in_a_file_and_keeps_its_format() {
        let dir = project("replace");
        let path = dir.join("a.txt");
        let query = Query {
            text: r"(\w+)=(\w+)".into(),
            regex: true,
            ..Default::default()
        };
        let found = |query: &Query| {
            let files = Mutex::new(Vec::new());
            let add = |file| files.lock().unwrap().push(file);
            search(&dir, query, &HashMap::new(), &AtomicBool::new(false), &add).unwrap();
            files.into_inner().unwrap()
        };
        let replace = |query: &Query, with: &str| {
            let plan = Plan::new(query, with.into(), found(query)).unwrap();
            plan.replace_in_file(&plan.files[0])
        };
        std::fs::write(&path, b"\xE9 a=b\r\nc=d\r\n").unwrap();
        replace(&query, r"$2\n$1").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"\xE9 b\r\na\r\nd\r\nc\r\n");

        std::fs::write(&path, "a=b").unwrap();
        let plain = Query {
            text: "a=b".into(),
            ..Default::default()
        };
        replace(&plain, r"$2\n$1").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), br"$2\n$1");

        // A character that the file cannot hold leaves it as it is.
        std::fs::write(&path, b"\xE9 a=b").unwrap();
        assert!(replace(&plain, "\u{4e00}").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"\xE9 a=b");

        // Another program changed the file after the search.
        std::fs::write(&path, "a=b").unwrap();
        let plan = Plan::new(&plain, "x".into(), found(&plain)).unwrap();
        std::fs::write(&path, "a=b a=b").unwrap();
        assert!(plan.replace_in_file(&plan.files[0]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"a=b a=b");

        // The list looks the same, but a line that it does not show is another one.
        let lines = Query {
            text: r"a\n.*".into(),
            regex: true,
            ..Default::default()
        };
        std::fs::write(&path, "a\nold").unwrap();
        let plan = Plan::new(&lines, "x".into(), found(&lines)).unwrap();
        std::fs::write(&path, "a\nnew").unwrap();
        assert!(plan.replace_in_file(&plan.files[0]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"a\nnew");

        // The list shows only the first 1000.
        std::fs::write(&path, "a=b\n".repeat(MAX_IN_FILE + 1)).unwrap();
        assert!(replace(&plain, "x").is_err());

        let bytes_only = Query {
            text: r"(?-u:\xE9)".into(),
            regex: true,
            ..Default::default()
        };
        assert!(Plan::new(&bytes_only, String::new(), Vec::new()).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unsaved_text_counts_instead_of_the_file() {
        let dir = project("unsaved");
        let path = dir.join("a.txt");
        std::fs::write(&path, "old old").unwrap();
        let unsaved = HashMap::from([(path, Rope::from("new"))]);

        for (text, matches) in [("old", 0), ("new", 1)] {
            let query = Query {
                text: text.into(),
                ..Default::default()
            };
            let count = AtomicUsize::new(0);
            let add = |file: FileMatches| {
                count.fetch_add(file.matches.len(), Ordering::Relaxed);
            };
            search(&dir, &query, &unsaved, &AtomicBool::new(false), &add).unwrap();
            assert_eq!(count.into_inner(), matches, "{text}");
        }

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lists_the_open_files_of_a_project() {
        let dir = project("open");
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::write(dir.join(".gitignore"), "ignored.txt").unwrap();

        for name in ["a/b/c.txt", "a/b/other.txt", "a/ignored.txt"] {
            std::fs::write(dir.join(name), "").unwrap();
        }

        let names = ["a/b/c.txt", "a/ignored.txt", "a/gone.txt", "../elsewhere.txt"];
        let open = names.map(|name| (dir.join(name), Rope::new())).into();
        let found: Vec<PathBuf> = open_files(&dir, &open).collect();
        assert_eq!(found, [dir.join("a/b/c.txt")]);
        assert_eq!(open_files(&dir, &HashMap::new()).count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn many_matches_become_one_edit() {
        let replacer = |pattern: &str, with: &str| Replacer {
            pattern: regex::Regex::new(pattern).unwrap(),
            with: with.into(),
            expand: true,
        };
        let text = "ab".repeat(MANY_EDITS + 5);
        let (edits, count) = replacer("a(b)", "$1-")
            .edits(&text, "\n", 2..text.len() - 2)
            .unwrap();
        assert_eq!((edits.len(), count), (1, MANY_EDITS + 3));
        assert_eq!(edits[0].range, 2..text.len() - 2);
        assert_eq!(edits[0].text, "b-".repeat(MANY_EDITS + 3));

        let (edits, _) = replacer("a", "").edits("xaa", "\n", 0..3).unwrap();
        assert_eq!(edits.len(), 2);
        // The new text would be far larger than the limit.
        let large = "a".repeat(1 << 20);
        assert!(
            replacer("a+", &"$0".repeat(1000))
                .edits(&large, "\n", 0..large.len())
                .is_none()
        );
    }

    #[test]
    fn a_part_of_the_text_is_searched_on_its_own() {
        let find = |pattern: &str, text: &str, within| {
            let pattern = regex::Regex::new(pattern).unwrap();
            let found = find_in(&pattern, text, within);

            found.map(|r| (r.start, r.end)).collect::<Vec<_>>()
        };
        assert_eq!(find("aa", "aaa", 1..3), [(1, 3)]);
        assert_eq!(find("a", "aaa", 1..2), [(1, 2)]);
        assert_eq!(find(r"\bb", "ab b", 1..4), [(3, 4)]);
        assert_eq!(find("a*", "\u{e9}a\u{e9}", 0..5), [(2, 3)]);
    }

    #[test]
    fn matches_may_be_line_ends_and_may_span_lines() {
        let find = |text: &str, regex: &str| {
            let query = Query {
                text: regex.into(),
                regex: true,
                ..Default::default()
            };
            let (matches, _) = search_bytes(&query.compile().unwrap(), text.as_bytes());

            matches
                .into_iter()
                .map(|m| (m.line, m.range, m.preview[m.in_preview].to_owned()))
                .collect::<Vec<_>>()
        };
        assert_eq!(find("a\n   \nb", r"\n").len(), 2);
        assert_eq!(find("a\r\n\r\nb", r"\n").len(), 2);
        assert_eq!(find("one\r\ntwo\r\n", "^two$"), [(1, 0..3, "two".into())]);
        assert_eq!(find("x one\ntwo", r"one\ntwo"), [(0, 2..9, "one".into())]);
        assert_eq!(find("one\r\n", "one.*"), [(0, 0..3, "one".into())]);
    }

    #[test]
    fn places_are_those_in_the_editor() {
        let dir = project("encodings");
        std::fs::write(dir.join("bom.txt"), b"\xEF\xBB\xBFneedle1").unwrap();
        std::fs::write(dir.join("ansi.txt"), b"\xE9 needle1").unwrap();
        let wide: Vec<u8> = "\u{FEFF}\u{e9} needle1"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        std::fs::write(dir.join("wide.txt"), wide).unwrap();
        let query = Query {
            text: "needle1".into(),
            ..Default::default()
        };
        assert_eq!(
            run(&dir, query),
            [
                ("ansi.txt".into(), 0, 3..10),
                ("bom.txt".into(), 0, 0..7),
                ("wide.txt".into(), 0, 3..10)
            ]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_with_too_many_matches_says_so() {
        let pattern = RegexBuilder::new("x").build().unwrap();
        assert!(!search_bytes(&pattern, &b"x".repeat(MAX_IN_FILE)).1);
        let (matches, cut) = search_bytes(&pattern, &b"x".repeat(MAX_IN_FILE + 1));
        assert_eq!((matches.len(), cut), (MAX_IN_FILE, true));
    }

    #[test]
    fn a_wrong_regex_is_an_error() {
        let query = Query {
            text: "(".into(),
            regex: true,
            ..Default::default()
        };
        assert!(
            search(
                Path::new("."),
                &query,
                &HashMap::new(),
                &AtomicBool::new(false),
                &|_| ()
            )
            .is_err()
        );
    }

    #[test]
    fn previews_are_cut_around_the_match() {
        let line = format!("{}needle{}", "é".repeat(500), "x".repeat(5000));
        let (text, at) = preview(line.as_bytes(), 1000..1006);
        assert_eq!(&text[at], "needle");
        assert!(text.len() < 500 && text.starts_with('é'));
    }

    #[test]
    fn a_name_may_end_with_a_place() {
        assert_eq!(split_place("a.ts"), ("a.ts", None));
        assert_eq!(split_place("a.ts:"), ("a.ts", None));
        assert_eq!(split_place("a.ts:12"), ("a.ts", Some((12, 1))));
        assert_eq!(split_place(r"C:\a.ts:12:3"), (r"C:\a.ts", Some((12, 3))));
        assert_eq!(split_place(r"C:\a.ts"), (r"C:\a.ts", None));
        assert_eq!(split_place(":7"), ("", Some((7, 1))));
        assert_eq!(split_place("a:0"), ("a:0", None));
    }

    #[test]
    fn file_names_rank_above_folders() {
        let files = [
            "app/user/index.ts",
            "lib/abuser.ts",
            "app/user.ts",
            "docs/up/see/readme.md",
        ];
        let order: Vec<usize> = rank("user", files.iter().copied(), 10)
            .into_iter()
            .map(|(i, _)| i)
            .collect();
        assert_eq!(order, [2, 1, 0, 3]);
        assert_eq!(
            rank("apidx", files.iter().copied(), 10)[0],
            (0, vec![0, 2, 9, 11, 13])
        );
        assert!(rank("zzz", files.iter().copied(), 10).is_empty());
    }
}
