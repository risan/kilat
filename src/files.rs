//! Writing files without losing them.

#[cfg(windows)]
use crate::wsl;
use std::fmt;
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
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

/// Reads a file to its end. None when it has more bytes than `most`, also when it grows meanwhile.
pub fn read_limited(file: File, most: u64) -> io::Result<Option<Vec<u8>>> {
    let size = file.metadata()?.len();

    if size > most {
        return Ok(None);
    }

    let mut bytes = Vec::with_capacity(size as usize + 1);
    file.take(most + 1).read_to_end(&mut bytes)?;

    Ok(Some(bytes).filter(|b| b.len() as u64 <= most))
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

/// Tells whether a path still leads to the same thing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    is_folder: bool,
    created: Option<SystemTime>,
    /// A folder changes with everything in it, so this is for files only.
    stamp: Option<Stamp>,
}

impl Identity {
    /// Of the link itself when the path is one.
    pub fn of(path: &Path) -> io::Result<Self> {
        let meta = fs::symlink_metadata(path)?;

        Ok(Self {
            is_folder: meta.is_dir(),
            created: meta.created().ok(),
            stamp: Stamp::from_metadata(&meta).filter(|_| !meta.is_dir()),
        })
    }
}

/// True only when there is nothing: a folder that cannot be reached says nothing about its files.
pub fn is_gone(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

/// A path from `canonicalize` as people write it.
#[cfg(windows)]
fn usual_form(path: &str) -> String {
    match path.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(path).to_owned(),
    }
}

/// The path with the upper and lower case of the names on the disk. Links stay as they are.
#[cfg(windows)]
pub fn real_case(path: &Path) -> PathBuf {
    let plain = |text: &str| text.replace('/', "\\").to_lowercase();

    // Names in WSL differ when their case differs.
    if wsl_path(path).is_none()
        && let Ok(real) = fs::canonicalize(path)
        && let (Some(old), Some(real)) = (path.to_str(), real.to_str())
    {
        let real = usual_form(real);

        if plain(old) == plain(&real) {
            return real.into();
        }
    }

    path.to_owned()
}

#[cfg(not(windows))]
pub fn real_case(path: &Path) -> PathBuf {
    path.to_owned()
}

/// Gives a file or folder another name. An error when something with that name exists.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let result = move_to_free(from, to);

    if result
        .as_ref()
        .is_err_and(|e| e.kind() == io::ErrorKind::AlreadyExists)
    {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Something with this name exists already.",
        ));
    }

    result
}

/// Windows checks and renames in one step. Another case of the same name is fine there.
#[cfg(windows)]
fn move_to_free(from: &Path, to: &Path) -> io::Result<()> {
    use windows::Win32::Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW};
    use windows::core::HSTRING;

    unsafe { MoveFileExW(&HSTRING::from(from), &HSTRING::from(to), MOVE_FILE_FLAGS(0)) }
        .map_err(|_| io::Error::last_os_error())
}

#[cfg(not(windows))]
fn move_to_free(from: &Path, to: &Path) -> io::Result<()> {
    match fs::symlink_metadata(to) {
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => fs::rename(from, to),
        Err(error) => Err(error),
    }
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

    // Late, because writing a large file takes a while.
    let ready = filled.and_then(|_| check(&target, expect));

    let old = match ready {
        Ok(old) => old,
        Err(error) => {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
    };

    let stamp = Stamp::of(&temp);
    let result = match old {
        Some(_) => swap(&temp, &target, expect),
        None => publish(&temp, &target),
    };

    match result {
        Ok(()) => Ok(stamp),
        // The answer of WSL got lost, but the new content is in its place.
        Err(Failure::Unclear) if !temp.exists() && Stamp::of(&target) == stamp => Ok(stamp),
        Err(Failure::Unclear) => Err(io::Error::other(format!(
            "The file system did not answer. The complete new content is in {}",
            temp.display()
        ))),
        Err(Failure::Untouched(error)) => {
            let _ = fs::remove_file(&temp);
            Err(error)
        }
    }
}

enum Failure {
    /// The old file is as it was.
    Untouched(io::Error),
    #[cfg_attr(not(windows), allow(dead_code))]
    Unclear,
}

/// The version that is about to be replaced, or an error when it is not the expected one.
fn check(target: &Path, expect: Expect) -> io::Result<Option<Stamp>> {
    let old = match fs::metadata(target) {
        Ok(meta) if meta.permissions().readonly() => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "The file is read-only.",
            ));
        }
        Ok(meta) => Stamp::from_metadata(&meta),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        // An unknown version must not be replaced.
        Err(error) => return Err(error),
    };

    match expect {
        Expect::Version(wanted) if wanted != old => Err(io::Error::other(Conflict)),
        _ => Ok(old),
    }
}

fn temp_path(target: &Path) -> PathBuf {
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let stamp = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());

    target.with_file_name(format!(".{name}.{:x}-{stamp:x}.tmp", std::process::id()))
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

/// Gives a new file its name. Never replaces a file that another program made meanwhile.
#[cfg(not(windows))]
fn publish(temp: &Path, target: &Path) -> Result<(), Failure> {
    fs::hard_link(temp, target).map_err(|error| {
        Failure::Untouched(if error.kind() == io::ErrorKind::AlreadyExists {
            io::Error::other(Conflict)
        } else {
            error
        })
    })?;
    let _ = fs::remove_file(temp);

    Ok(())
}

/// Puts the temporary file in the place of the old file in one step, with the permissions of the
/// old file.
#[cfg(not(windows))]
fn swap(temp: &Path, target: &Path, _: Expect) -> Result<(), Failure> {
    fs::metadata(target)
        .and_then(|meta| fs::set_permissions(temp, meta.permissions()))
        .and_then(|_| fs::rename(temp, target))
        .map_err(Failure::Untouched)
}

#[cfg(windows)]
fn publish(temp: &Path, target: &Path) -> Result<(), Failure> {
    use windows::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    use windows::core::HSTRING;

    if let (Some((_, new)), Some((_, old))) = (wsl_path(temp), wsl_path(target)) {
        let (new, old) = (wsl::quote(&new), wsl::quote(&old));

        return in_wsl(
            target,
            &format!(
                "if ln -T -- {new} {old}; then rm -f -- {new}; elif [ -e {old} ]; then exit {CONFLICT}; else exit 1; fi"
            ),
        );
    }

    unsafe {
        MoveFileExW(
            &HSTRING::from(temp),
            &HSTRING::from(target),
            MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|error| {
        Failure::Untouched(if target.exists() {
            io::Error::other(Conflict)
        } else {
            error.into()
        })
    })
}

/// The exit code of the scripts for another version than the expected one.
#[cfg(windows)]
const CONFLICT: i32 = 75;

#[cfg(windows)]
fn in_wsl(target: &Path, script: &str) -> Result<(), Failure> {
    // Starts the shell when there is none. After this, a missing answer means that the script may have run.
    if wsl::run(target, "/", "true").is_none() {
        return Err(Failure::Untouched(io::Error::other(
            "WSL does not answer. Save the file again.",
        )));
    }

    match wsl::run(target, "/", script) {
        Some((0, _)) => Ok(()),
        Some((CONFLICT, _)) => Err(Failure::Untouched(io::Error::other(Conflict))),
        Some(_) => Err(Failure::Untouched(io::Error::other(
            "Linux does not allow to replace this file. Look at the permissions of its folder.",
        ))),
        None => Err(Failure::Unclear),
    }
}

#[cfg(windows)]
fn swap(temp: &Path, target: &Path, expect: Expect) -> Result<(), Failure> {
    use windows::Win32::Foundation::{ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED};
    use windows::Win32::Storage::FileSystem::{REPLACE_FILE_FLAGS, ReplaceFileW};
    use windows::core::HSTRING;

    // Windows cannot see the owner and the executable bit of a file in WSL, so WSL does it itself.
    if let (Some((_, new)), Some((_, old))) = (wsl_path(temp), wsl_path(target)) {
        let (new, old) = (wsl::quote(&new), wsl::quote(&old));
        // Checked again over there, since starting a shell takes a moment.
        let guard = match expect {
            Expect::Version(Some(stamp)) => {
                let time = stamp.modified.duration_since(SystemTime::UNIX_EPOCH);
                let time = time.map_or(0, |d| d.as_secs());

                format!(
                    "{{ [ \"$(stat -c '%s %Y' -- {old})\" = '{} {time}' ] || exit {CONFLICT}; }} && ",
                    stamp.size
                )
            }
            _ => String::new(),
        };

        return in_wsl(
            target,
            &format!(
                "{guard}cp --attributes-only --preserve=mode,ownership -- {old} {new} && mv -fT -- {new} {old}"
            ),
        );
    }

    let (new, old) = (HSTRING::from(temp), HSTRING::from(target));
    let mut tries = 5;

    loop {
        // This keeps the permissions, the attributes and the creation time.
        let replaced = unsafe { ReplaceFileW(&old, &new, None, REPLACE_FILE_FLAGS(0), None, None) };

        let Err(error) = replaced else {
            return Ok(());
        };

        if !target.exists() {
            // It stopped half way: the old file is gone and the new one was not renamed.
            return fs::rename(temp, target).map_err(|_| Failure::Unclear);
        }

        // A drive without this function has no permissions to keep either.
        if [ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED]
            .iter()
            .any(|e| e.to_hresult() == error.code())
        {
            return fs::rename(temp, target).map_err(Failure::Untouched);
        }

        tries -= 1;

        if tries == 0 {
            return Err(Failure::Untouched(io::Error::other(format!(
                "Another program may be using the file. {}",
                error.message()
            ))));
        }

        // A virus scanner may hold the file for a moment. Meanwhile somebody may change it.
        std::thread::sleep(std::time::Duration::from_millis(20));
        check(target, expect).map_err(Failure::Untouched)?;
    }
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
    fn a_rename_replaces_nothing() {
        let dir = folder("rename");
        let (a, b) = (dir.join("a"), dir.join("b"));
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        assert_eq!(rename(&a, &b).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&b).unwrap(), b"b");
        rename(&a, &dir.join("A")).unwrap();
        assert_eq!(fs::read(dir.join("A")).unwrap(), b"a");
        assert!(rename(&dir.join("gone"), &dir.join("c")).is_err());

        // A link does not count as the file that it leads to.
        #[cfg(unix)]
        {
            let link = dir.join("link");
            std::os::unix::fs::symlink(&b, &link).unwrap();
            assert!(rename(&link, &b).is_err());
            assert_eq!(fs::read(&b).unwrap(), b"b");
        }

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_path_can_lead_to_something_else_later() {
        let dir = folder("identity");
        let path = dir.join("a");
        assert!(is_gone(&path) && Identity::of(&path).is_err());
        fs::write(&path, "a").unwrap();
        let old = Identity::of(&path).unwrap();
        assert_eq!(old, Identity::of(&path).unwrap());
        fs::write(&path, "ab").unwrap();
        assert_ne!(old, Identity::of(&path).unwrap());
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(!is_gone(&path));
        let folder = Identity::of(&path).unwrap();
        assert_ne!(old, folder);
        fs::write(path.join("new"), "").unwrap();
        assert_eq!(folder, Identity::of(&path).unwrap());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_path_gets_the_case_of_the_disk() {
        // The folder for temporary files can have a short name, such as `RUNNER~1`.
        let dir = fs::canonicalize(folder("case")).unwrap();
        let dir = PathBuf::from(usual_form(dir.to_str().unwrap()));
        let path = dir.join("One.TXT");
        fs::write(&path, "").unwrap();
        let wrong = path.to_str().unwrap().to_lowercase().replace('\\', "/");
        assert!(real_case(Path::new(&wrong)).ends_with("One.TXT"));
        assert_eq!(real_case(&dir.join("gone")), dir.join("gone"));
        fs::remove_dir_all(dir).unwrap();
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
    fn a_new_file_never_replaces_one_that_appeared_meanwhile() {
        let dir = folder("publish");
        let (temp, target) = (dir.join("new"), dir.join("old"));
        fs::write(&temp, "mine").unwrap();
        fs::write(&target, "from another program").unwrap();
        assert!(matches!(
            publish(&temp, &target),
            Err(Failure::Untouched(e)) if is_conflict(&e)
        ));
        assert_eq!(fs::read(&target).unwrap(), b"from another program");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_swap_leaves_the_old_file_alone() {
        let dir = folder("swap");
        let target = dir.join("old");
        fs::write(&target, "a much longer text").unwrap();
        // There is nothing to put in its place.
        assert!(swap(&dir.join("missing"), &target, Expect::Anything).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"a much longer text");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_read_stops_at_its_limit() {
        let dir = folder("limit");
        let path = dir.join("a.txt");
        fs::write(&path, "12345").unwrap();
        let read = |most| read_limited(File::open(&path).unwrap(), most).unwrap();
        assert_eq!(read(5), Some(b"12345".to_vec()));
        assert_eq!(read(4), None);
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
