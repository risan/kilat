//! Reads changes from git, by running the installed `git`. It never writes to the repository.

use crate::files::wsl_path;
use imara_diff::{Algorithm, Diff, InternedInput};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::Command;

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

/// A command that shows no console window. Files inside WSL use the git of WSL.
fn git(root: &Path) -> Command {
    let mut command = match wsl_path(root).filter(|_| cfg!(windows)) {
        Some((distro, inside)) => {
            let mut command = Command::new("wsl.exe");
            command.args(["-d", &distro, "--cd", &inside, "--exec", "git"]);

            command
        }
        None => {
            let mut command = Command::new("git");
            command.current_dir(root);

            command
        }
    };

    // A folder from someone else may name a program in core.fsmonitor; git status would run it.
    command.args(["-c", "core.fsmonitor=false", "--no-optional-locks"]);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    command
}

pub fn status(root: &Path) -> Option<RepoStatus> {
    let output = git(root)
        .args(["status", "--porcelain=v1", "-z", "-uall", "--branch"])
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    Some(parse_status(root, &String::from_utf8_lossy(&output.stdout)))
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

fn join(root: &Path, relative: &str) -> PathBuf {
    let mut path = root.to_owned();
    path.extend(relative.split('/'));

    path
}

/// The content of a file in the last commit, or None when it is not there.
pub fn head_file(root: &Path, relative: &str) -> Option<Vec<u8>> {
    let output = git(root)
        .args(["cat-file", "blob", &format!("HEAD:{relative}")])
        .output()
        .ok()?;

    output.status.success().then_some(output.stdout)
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
    use super::*;

    #[test]
    fn status_is_parsed() {
        let text = "## main...origin/main [ahead 1]\0 M src/a b.rs\0R  new.rs\0old.rs\0?? x/é.txt\0D  gone\0UU both\0";
        let status = parse_status(Path::new("/r"), text);
        assert_eq!(status.branch, "main");
        let found: Vec<_> = status
            .changes
            .iter()
            .map(|c| (c.path.to_str().unwrap(), c.status))
            .collect();
        assert_eq!(
            found,
            [
                ("/r/both", Status::Conflict),
                ("/r/gone", Status::Deleted),
                ("/r/new.rs", Status::Renamed),
                ("/r/src/a b.rs", Status::Modified),
                ("/r/x/é.txt", Status::Added),
            ]
        );
        assert_eq!(status.changes[2].old, "old.rs");
        assert_eq!(
            parse_status(Path::new("/r"), "## No commits yet on trunk\0").branch,
            "trunk"
        );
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
        assert_eq!((old, new), (vec![4..9], vec![4..7]));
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
        assert_eq!(head_file(&root, "sub/a.txt").unwrap(), b"one\n");
        assert_eq!(head_file(&root, "sub/b.txt"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
