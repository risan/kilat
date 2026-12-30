//! Reads changes from git, by running the installed `git`. It never writes to the repository.

use crate::files::wsl_path;
use crate::wsl;
use imara_diff::{Algorithm, Diff, InternedInput};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Modified,
    Added,
    Deleted,
    Renamed,
    Conflict,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: PathBuf,
    /// The path in HEAD, relative to the root, with forward slashes.
    pub old: String,
    pub status: Status,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepoStatus {
    pub root: PathBuf,
    pub branch: String,
    pub changes: Vec<Change>,
}

/// Changed lines: `before` in the old text became `after` in the new one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub before: Range<u32>,
    pub after: Range<u32>,
}

/// The folder at or above `path` that has a `.git`.
pub fn find_root(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|p| p.join(".git").exists())
        .map(Path::to_owned)
}

#[cfg(windows)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Settings for every start of git. A folder from someone else may name programs in its git
/// settings, and none of them may run: here the watcher of `git status`, below everything that
/// contacts a server.
const SAFE: [&str; 3] = ["-c", "core.fsmonitor=false", "--no-optional-locks"];
const NO_SERVER: (&str, &str) = ("GIT_ALLOW_PROTOCOL", "none");

/// Runs git with the exit code and the output, or None when it does not start.
pub(crate) fn run(root: &Path, args: &[&str]) -> Option<(i32, Vec<u8>)> {
    let mut output = Vec::new();

    if let Some(code) = stream_in_wsl(root, args, "", &|| false, |bytes| output.extend_from_slice(bytes)) {
        return Some((code, output));
    }

    let mut command = Command::new("git");
    command
        .current_dir(root)
        .args(SAFE)
        .args(args)
        .env(NO_SERVER.0, NO_SERVER.1)
        .stdin(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let output = command.output().ok()?;

    Some((output.status.code()?, output.stdout))
}

/// Runs git inside WSL, for a folder there. `raw` are more arguments, already written for the shell.
/// `found` gets the output piece by piece.
pub(crate) fn stream_in_wsl(
    root: &Path,
    args: &[&str],
    raw: &str,
    stop: &dyn Fn() -> bool,
    found: impl FnMut(&[u8]),
) -> Option<i32> {
    let (_, inside) = wsl_path(root).filter(|_| cfg!(windows))?;
    let args: Vec<String> = SAFE.iter().chain(args).map(|a| wsl::quote(a)).collect();
    let (name, value) = NO_SERVER;
    let script = format!("exec env LC_ALL=C {name}={value} git {} {raw}", args.join(" "));

    wsl::stream(root, &inside, &script, stop, found)
}

fn git(root: &Path, args: &[&str]) -> Option<Vec<u8>> {
    run(root, args).filter(|r| r.0 == 0).map(|r| r.1)
}

/// Options that switch off the filters that the repository itself defines. Filters from the settings
/// of the user, for example for large files, stay on. None when git cannot tell.
fn without_filters(root: &Path) -> Option<Vec<String>> {
    let (code, output) = run(
        root,
        &[
            "config",
            "--show-scope",
            "--name-only",
            "-z",
            "--get-regexp",
            r"^filter\.",
        ],
    )?;

    // 1 means that there are none.
    if code > 1 {
        return None;
    }

    let mut parts = output.split(|b| *b == 0).map(String::from_utf8_lossy);
    let mut options = Vec::new();

    while let (Some(scope), Some(key)) = (parts.next(), parts.next()) {
        if matches!(&*scope, "local" | "worktree")
            && let Some((filter, _)) = key.rsplit_once('.')
        {
            for setting in ["clean=", "smudge=", "process=", "required=false"] {
                options.extend(["-c".to_owned(), format!("{filter}.{setting}")]);
            }
        }
    }

    Some(options)
}

pub fn status(root: &Path) -> Option<RepoStatus> {
    let filters = without_filters(root)?;
    let mut args: Vec<&str> = filters.iter().map(String::as_str).collect();
    // The settings of a submodule are not checked, so git must not look into it.
    args.extend([
        "status",
        "--porcelain=v1",
        "-z",
        "-uall",
        "--branch",
        "--ignore-submodules=dirty",
    ]);

    Some(parse_status(root, &String::from_utf8_lossy(&git(root, &args)?)))
}

fn parse_status(root: &Path, text: &str) -> RepoStatus {
    let mut status = RepoStatus {
        root: root.to_owned(),
        ..Default::default()
    };
    let mut entries = text.split('\0').filter(|e| !e.is_empty());

    while let Some(entry) = entries.next() {
        if let Some(branch) = entry.strip_prefix("## ") {
            let name = branch.strip_prefix("No commits yet on ").unwrap_or(branch);
            status.branch = name.split("...").next().unwrap_or(name).to_owned();
            continue;
        }

        let (Some(code), Some(path)) = (entry.get(..2), entry.get(3..)) else {
            continue;
        };

        let old = if code.contains(['R', 'C']) {
            entries.next().unwrap_or(path)
        } else {
            path
        };
        let kind = match code {
            "DD" | "AA" => Status::Conflict,
            c if c.contains('U') => Status::Conflict,
            c if c.contains(['R', 'C']) => Status::Renamed,
            c if c.contains('D') => Status::Deleted,
            "??" => Status::Added,
            c if c.contains('A') => Status::Added,
            _ => Status::Modified,
        };
        status.changes.push(Change {
            path: join(root, path),
            old: old.to_owned(),
            status: kind,
        });
    }

    status.changes.sort_by(|a, b| a.path.cmp(&b.path));

    status
}

pub(crate) fn join(root: &Path, relative: &str) -> PathBuf {
    let mut path = root.to_owned();
    path.extend(relative.split('/'));

    path
}

/// A file in the last commit.
#[derive(Debug, PartialEq, Eq)]
pub enum HeadFile {
    Content(Vec<u8>),
    Missing,
    TooLarge,
}

/// Larger files are not compared.
pub const MAX_COMPARED: u64 = 20 << 20;
const MAX_COMPARED_LINES: usize = 500_000;

/// Whether a text is small enough to compare. Many short lines need more memory than a few long ones.
pub fn is_comparable(text: &str) -> bool {
    text.len() as u64 <= MAX_COMPARED
        && memchr::memchr_iter(b'\n', text.as_bytes()).count() <= MAX_COMPARED_LINES
}

/// None when git gives no answer.
pub fn head_file(root: &Path, relative: &str) -> Option<HeadFile> {
    let (code, list) = run(
        root,
        &["ls-tree", "-z", "-l", "--full-tree", "HEAD", "--", relative],
    )?;

    if code != 0 {
        // Before the first commit there is no HEAD.
        let head = run(root, &["rev-parse", "--verify", "-q", "HEAD"])?;
        return (head.0 == 1).then_some(HeadFile::Missing);
    }

    // "100644 blob <id>  <size>\t<path>"
    let list = String::from_utf8_lossy(&list);
    let mut parts = list.split_whitespace().skip(1);
    let (Some("blob"), Some(id), Some(size)) = (parts.next(), parts.next(), parts.next()) else {
        return Some(HeadFile::Missing);
    };

    if size.parse::<u64>().ok()? > MAX_COMPARED {
        return Some(HeadFile::TooLarge);
    }

    git(root, &["cat-file", "blob", id]).map(HeadFile::Content)
}

/// The path that git uses for a file below `root`.
pub fn relative(root: &Path, path: &Path) -> Option<String> {
    Some(path.strip_prefix(root).ok()?.to_str()?.replace('\\', "/"))
}

fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive('\n')
        .map(|l| l.trim_end_matches(['\n', '\r']))
}

/// Compares two texts line by line. Line endings do not count, because git may convert them.
pub fn diff(before: &str, after: &str) -> Vec<Hunk> {
    let mut input = InternedInput::default();
    input.update_before(lines(before));
    input.update_after(lines(after));
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_no_heuristic(&input);

    diff.hunks()
        .map(|h| Hunk {
            before: h.before,
            after: h.after,
        })
        .collect()
}

/// The parts of two versions of a line that differ, as byte ranges. Empty when little is the same.
pub fn diff_words(before: &str, after: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    fn words(line: &str) -> Vec<&str> {
        let mut words: Vec<&str> = Vec::new();
        let mut start = 0;
        let mut previous = None;

        for (at, c) in line.char_indices() {
            let word = c.is_alphanumeric() || c == '_';

            if at > start && !(word && previous == Some(true)) {
                words.push(&line[start..at]);
                start = at;
            }

            previous = Some(word);
        }

        words.push(&line[start..]);

        words
    }

    fn ranges(words: &[&str], changed: impl Iterator<Item = Range<u32>>) -> Vec<Range<usize>> {
        let mut offsets = vec![0];

        for word in words {
            offsets.push(offsets.last().unwrap() + word.len());
        }

        changed
            .filter(|r| !r.is_empty())
            .map(|r| offsets[r.start as usize]..offsets[r.end as usize])
            .collect()
    }

    if before.len() + after.len() > 4000 {
        return Default::default();
    }

    let (old, new) = (words(before), words(after));
    let mut input = InternedInput::default();
    input.update_before(old.iter().copied());
    input.update_after(new.iter().copied());
    let diff = Diff::compute(Algorithm::Histogram, &input);
    let old_ranges = ranges(&old, diff.hunks().map(|h| h.before));
    let new_ranges = ranges(&new, diff.hunks().map(|h| h.after));
    let changed: usize = old_ranges.iter().chain(&new_ranges).map(|r| r.len()).sum();

    if changed * 10 > (before.len() + after.len()) * 7 {
        return Default::default();
    }

    (old_ranges, new_ranges)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::single_range_in_vec_init)]
    use super::*;

    #[test]
    fn status_is_parsed() {
        let text = "## main...origin/main [ahead 1]\0 M src/a b.rs\0R  new.rs\0old.rs\0?? x/é.txt\0D  gone\0UU both\0";
        let status = parse_status(Path::new("/r"), text);
        assert_eq!(status.branch, "main");
        let found: Vec<_> = status
            .changes
            .iter()
            .map(|c| (c.path.clone(), c.status))
            .collect();
        let path = |name| join(Path::new("/r"), name);
        assert_eq!(
            found,
            [
                (path("both"), Status::Conflict),
                (path("gone"), Status::Deleted),
                (path("new.rs"), Status::Renamed),
                (path("src/a b.rs"), Status::Modified),
                (path("x/é.txt"), Status::Added),
            ]
        );
        assert_eq!(status.changes[2].old, "old.rs");
        assert_eq!(
            parse_status(Path::new("/r"), "## No commits yet on trunk\0").branch,
            "trunk"
        );
    }

    fn repository(name: &str) -> (PathBuf, impl Fn(&[&str])) {
        let dir = std::env::temp_dir().join(format!("kilat-git-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.clone();
        let git = move |args: &[&str]| {
            let user = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
            let done = Command::new("git")
                .current_dir(&root)
                .args(user)
                .args(args)
                .output();
            assert!(done.unwrap().status.success(), "{args:?}");
        };
        git(&["init", "-q"]);

        (dir, git)
    }

    #[test]
    fn the_committed_file_is_content_or_missing_or_too_large() {
        let (dir, git) = repository("head");
        assert_eq!(
            head_file(&dir, "a b.txt"),
            Some(HeadFile::Missing),
            "no commit yet"
        );
        std::fs::write(dir.join("a b.txt"), "one").unwrap();
        std::fs::write(dir.join("large"), vec![0; MAX_COMPARED as usize + 1]).unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "first"]);
        assert_eq!(
            head_file(&dir, "a b.txt"),
            Some(HeadFile::Content(b"one".to_vec()))
        );
        assert_eq!(head_file(&dir, "other"), Some(HeadFile::Missing));
        assert_eq!(head_file(&dir, "large"), Some(HeadFile::TooLarge));
        std::fs::remove_dir_all(dir.join(".git/objects")).unwrap();
        assert_eq!(
            head_file(&dir, "a b.txt"),
            None,
            "a broken repository is not a missing file"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn programs_named_by_a_repository_never_run() {
        let (dir, git) = repository("filters");
        std::fs::write(dir.join("a.txt"), "one").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "first"]);
        let ran = dir.join("ran");
        let program = format!("touch '{}'; cat", ran.display());
        std::fs::write(dir.join(".gitattributes"), "*.txt filter=evil.name").unwrap();
        git(&["config", "filter.evil.name.clean", &program]);
        git(&["config", "filter.evil.name.required", "true"]);
        git(&["config", "core.fsmonitor", &program]);
        std::fs::write(dir.join("a.txt"), "two").unwrap();
        let status = status(&dir).unwrap();
        assert_eq!(status.changes.len(), 2);
        assert!(!ran.exists(), "git ran a program of the repository");
        git(&["status"]);
        assert!(ran.exists(), "the test repository would run a program");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hunks_ignore_line_endings() {
        let hunks = diff("a\nb\nc\nd\n", "a\r\nB\r\nc\r\nd\r\ne\r\n");
        assert_eq!(
            hunks,
            [
                Hunk {
                    before: 1..2,
                    after: 1..2
                },
                Hunk {
                    before: 4..4,
                    after: 4..5
                }
            ]
        );
        assert_eq!(diff("a", "a\n"), []);
    }

    #[test]
    fn word_differences_are_found() {
        let (old, new) = diff_words("let total = a + b;", "let sum = a + b;");
        assert_eq!(old, [4..9]);
        assert_eq!(new, [4..7]);
        assert_eq!(diff_words("abc", "xyz"), (vec![], vec![]));
    }

    #[test]
    fn a_real_repository_works() {
        let dir = std::env::temp_dir().join(format!("kilat-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let run = |args: &[&str]| {
            let identity = [
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
            ];
            assert!(
                Command::new("git")
                    .current_dir(&dir)
                    .args(identity)
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        };
        std::fs::write(dir.join("sub/a.txt"), "one\n").unwrap();
        run(&["init", "-q", "-b", "main"]);
        run(&["add", "."]);
        run(&["commit", "-qm", "x"]);
        std::fs::write(dir.join("sub/a.txt"), "two\n").unwrap();

        let root = find_root(&dir.join("sub/a.txt")).unwrap();
        let status = status(&root).unwrap();
        assert_eq!((status.branch.as_str(), status.changes.len()), ("main", 1));
        assert_eq!(
            head_file(&root, "sub/a.txt").unwrap(),
            HeadFile::Content(b"one\n".to_vec())
        );
        assert_eq!(head_file(&root, "sub/b.txt"), Some(HeadFile::Missing));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
