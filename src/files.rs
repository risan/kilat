//! Writing files without losing them.

#[cfg(windows)]
use crate::wsl;
use std::fmt;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Time and size of a file. A different stamp means that another program changed the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    modified: SystemTime,
    pub size: u64,
}

impl Stamp {
    pub fn of(path: &Path) -> Option<Self> {
        Self::from_metadata(&fs::metadata(path).ok()?)
    }

    pub fn from_metadata(meta: &Metadata) -> Option<Self> {
        Some(Self {
            modified: meta.modified().ok()?,
            size: meta.len(),
        })
    }
}

/// What a write may replace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect {
    Anything,
    /// Only this version of the file; with None there must be no file.
    Version(Option<Stamp>),
}

/// The error of a write that found another version of the file than it expected.
#[derive(Debug)]
struct Conflict;

impl fmt::Display for Conflict {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Another program changed the file.")
    }
}

impl std::error::Error for Conflict {}

pub fn is_conflict(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|e| e.is::<Conflict>())
}

/// Writes a file so that a crash or a full disk leaves either the old or the new content.
pub fn write(path: &Path, expect: Expect, bytes: &[u8]) -> io::Result<Option<Stamp>> {
    write_with(path, expect, |file| file.write_all(bytes))
}

/// The same for content that is produced piece by piece. `fill` may read the old file meanwhile.
/// Returns the stamp of what was written.
pub fn write_with(
    path: &Path,
    expect: Expect,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<Option<Stamp>> {
    // Follow a link, so that the link itself stays.
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let temp = temp_path(&target);
    let mut file = File::create_new(&temp)?;
    let filled = fill(&mut file).and_then(|_| file.sync_all());
    drop(file);

    // The check comes as late as possible: writing a large file takes a while.
    let ready = filled.and_then(|_| match expect {
        Expect::Version(wanted) if Stamp::of(&target) != wanted => Err(io::Error::other(Conflict)),
        _ if fs::metadata(&target).is_ok_and(|m| m.permissions().readonly()) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The file is read-only.",
        )),
        _ => Ok(()),
    });

    if let Err(error) = ready {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }

    let stamp = Stamp::of(&temp);

    if !target.exists() {
        return rename(&temp, &target).map(|_| stamp);
    }

    if swap(&temp, &target) {
        return Ok(stamp);
    }

    copy_over(&temp, &target)
}

fn temp_path(target: &Path) -> PathBuf {
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let stamp = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());

    target.with_file_name(format!(".{name}.{:x}-{stamp:x}.tmp", std::process::id()))
}

fn rename(temp: &Path, target: &Path) -> io::Result<()> {
    fs::rename(temp, target).inspect_err(|_| {
        let _ = fs::remove_file(temp);
    })
}

/// Writes the finished content into the old file. That keeps all its permissions, also where
/// `swap` cannot. The temporary file stays until everything is written.
fn copy_over(temp: &Path, target: &Path) -> io::Result<Option<Stamp>> {
    // WSL did the swap but its answer did not arrive in time.
    if !temp.exists() {
        return Ok(Stamp::of(target));
    }

    let mut from = File::open(temp)?;
    let mut to = OpenOptions::new().write(true).open(target).inspect_err(|_| {
        let _ = fs::remove_file(temp);
    })?;
    let copied = io::copy(&mut from, &mut to)
        .and_then(|size| to.set_len(size))
        .and_then(|_| to.sync_all());
    drop(to);

    if let Err(error) = copied {
        let place = temp.display();
        return Err(io::Error::other(format!(
            "{error}\n\nThe complete new content is in {place}"
        )));
    }

    let _ = fs::remove_file(temp);

    Ok(Stamp::of(target))
}

/// A folder inside WSL, seen from Windows as `\\wsl.localhost\<distro>\...`: the distro and the Linux path.
pub fn wsl_path(path: &Path) -> Option<(String, String)> {
    let text = path.to_str()?.replace('/', "\\");
    let text = text
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| text.strip_prefix(r"\\"))?;
    let (server, rest) = text.split_once('\\')?;

    if !server.eq_ignore_ascii_case("wsl.localhost") && !server.eq_ignore_ascii_case("wsl$") {
        return None;
    }

    let (distro, inside) = rest.split_once('\\').unwrap_or((rest, ""));

    Some((distro.to_owned(), format!("/{}", inside.replace('\\', "/"))))
}

/// Puts the temporary file in the place of the old file in one step, with the permissions of the
/// old file. False when that is not possible here; then nothing changed.
#[cfg(not(windows))]
fn swap(temp: &Path, target: &Path) -> bool {
    fs::metadata(target)
        .and_then(|meta| fs::set_permissions(temp, meta.permissions()))
        .and_then(|_| fs::rename(temp, target))
        .is_ok()
}

#[cfg(windows)]
fn swap(temp: &Path, target: &Path) -> bool {
    use windows::Win32::Storage::FileSystem::{REPLACE_FILE_FLAGS, ReplaceFileW};
    use windows::core::HSTRING;

    // Windows cannot see the owner and the executable bit of a file in WSL, so WSL does it itself.
    if let (Some((_, new)), Some((_, old))) = (wsl_path(temp), wsl_path(target)) {
        let (new, old) = (wsl::quote(&new), wsl::quote(&old));
        let script =
            format!("cp --attributes-only --preserve=mode,ownership -- {old} {new} && mv -fT -- {new} {old}");

        return wsl::run(target, "/", &script).is_some_and(|r| r.0 == 0);
    }

    let (new, old) = (HSTRING::from(temp), HSTRING::from(target));

    // A virus scanner may hold the file for a moment.
    for _ in 0..5 {
        // This keeps the permissions, the attributes and the creation time.
        let replaced = unsafe { ReplaceFileW(&old, &new, None, REPLACE_FILE_FLAGS(0), None, None) };

        if replaced.is_ok() {
            return true;
        }

        if !target.exists() {
            // It stopped half way: the old file is gone and the new one was not renamed.
            return fs::rename(temp, target).is_ok();
        }

        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("kilat-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();

        path
    }

    #[test]
    fn a_write_replaces_the_file_and_leaves_nothing_behind() {
        let dir = folder("write");
        let path = dir.join("a.txt");
        write(&path, Expect::Version(None), b"first one").unwrap();
        write(&path, Expect::Anything, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_write_keeps_the_old_file() {
        let dir = folder("fail");
        let path = dir.join("a.txt");
        write(&path, Expect::Anything, b"one").unwrap();
        let result = write_with(&path, Expect::Anything, |file| {
            file.write_all(b"half")?;
            Err(io::Error::other("disk full"))
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"one");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_that_changed_meanwhile_is_not_replaced() {
        let dir = folder("conflict");
        let path = dir.join("a.txt");
        let first = write(&path, Expect::Version(None), b"one").unwrap();
        assert_eq!(first, Stamp::of(&path));
        let error = write_with(&path, Expect::Version(first), |file| {
            fs::write(&path, "from another program").unwrap();
            file.write_all(b"two")
        });
        assert!(is_conflict(&error.unwrap_err()));
        assert!(is_conflict(
            &write(&path, Expect::Version(None), b"two").unwrap_err()
        ));
        assert_eq!(fs::read(&path).unwrap(), b"from another program");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_copy_replaces_a_longer_file_completely() {
        let dir = folder("copy");
        let (temp, target) = (dir.join("new"), dir.join("old"));
        fs::write(&temp, "short").unwrap();
        fs::write(&target, "a much longer text").unwrap();
        assert_eq!(copy_over(&temp, &target).unwrap(), Stamp::of(&target));
        assert_eq!(fs::read(&target).unwrap(), b"short");
        assert!(!temp.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn wsl_folders_are_recognised() {
        let expected = Some(("Ubuntu".to_owned(), "/home/me/app".to_owned()));
        assert_eq!(
            wsl_path(Path::new(r"\\wsl.localhost\Ubuntu\home\me\app")),
            expected
        );
        assert_eq!(wsl_path(Path::new(r"\\?\UNC\wsl$\Ubuntu\home\me\app")), expected);
        assert_eq!(wsl_path(Path::new(r"\\server\share\app")), None);
        assert_eq!(wsl_path(Path::new(r"C:\app")), None);
    }
}
