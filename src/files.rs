//! Writing files without losing them.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Writes a file so that a crash or a full disk leaves either the old or the new content.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_with(path, |file| file.write_all(bytes))
}

/// The same for content that is produced piece by piece. `fill` may read the old file meanwhile.
pub fn write_with(path: &Path, fill: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    // Follow a link, so that the link itself stays.
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let temp = temp_path(&target);
    let result = (|| {
        let mut file = File::create_new(&temp)?;
        fill(&mut file)?;
        file.sync_all()
    })();

    if let Err(error) = result {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }

    swap(&temp, &target)
}

fn temp_path(target: &Path) -> PathBuf {
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos() as u64 ^ d.as_secs());

    target.with_file_name(format!(".{name}.{:x}-{stamp:x}.tmp", std::process::id()))
}

/// Moves the finished file in place. When it fails, the temporary file goes, unless it is the only
/// one with the content.
fn rename(temp: &Path, target: &Path) -> io::Result<()> {
    fs::rename(temp, target).inspect_err(|_| {
        if target.exists() {
            let _ = fs::remove_file(temp);
        }
    })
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

#[cfg(not(windows))]
fn swap(temp: &Path, target: &Path) -> io::Result<()> {
    if let Ok(meta) = fs::metadata(target) {
        fs::set_permissions(temp, meta.permissions())?;
    }

    rename(temp, target)
}

#[cfg(windows)]
fn swap(temp: &Path, target: &Path) -> io::Result<()> {
    use windows::Win32::Storage::FileSystem::{REPLACE_FILE_FLAGS, ReplaceFileW};
    use windows::core::HSTRING;

    if !target.exists() {
        return rename(temp, target);
    }

    if fs::metadata(target)?.permissions().readonly() {
        let _ = fs::remove_file(temp);

        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The file is read-only.",
        ));
    }

    // A rename inside WSL would drop the owner and the executable bit, so the content is copied over
    // the old file. The complete temporary file stays until that worked.
    if wsl_path(target).is_some() {
        let copied = File::open(temp).and_then(|mut from| {
            let mut to = fs::OpenOptions::new().write(true).open(target)?;
            let size = io::copy(&mut from, &mut to)?;
            to.set_len(size)?;
            to.sync_all()
        });

        if let Err(error) = copied {
            let place = temp.display();
            return Err(io::Error::other(format!(
                "{error}\n\nThe complete new content is in {place}"
            )));
        }

        return fs::remove_file(temp);
    }

    // ReplaceFileW keeps the permissions, the attributes and the creation time.
    let (new, old) = (HSTRING::from(temp), HSTRING::from(target));
    let replaced = unsafe { ReplaceFileW(&old, &new, None, REPLACE_FILE_FLAGS(0), None, None) };

    // Some network drives do not support it.
    replaced
        .map_err(io::Error::from)
        .or_else(|_| rename(temp, target))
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
        write(&path, b"one").unwrap();
        write(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_write_keeps_the_old_file() {
        let dir = folder("fail");
        let path = dir.join("a.txt");
        write(&path, b"one").unwrap();
        let result = write_with(&path, |file| {
            file.write_all(b"half")?;
            Err(io::Error::other("disk full"))
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"one");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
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
