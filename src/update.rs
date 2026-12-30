//! Looks for a new version once a day, and puts it in the place of the running program.

use crate::{settings, win};
use anyhow::{Context, Result, ensure};
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};
use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};

/// One line: the version and the SHA-256 of its `kilat.exe`.
const LATEST: &str = "https://github.com/risan/kilat/releases/latest/download/latest.txt";
const DOWNLOADS: &str = "https://github.com/risan/kilat/releases/download";
pub const PAGE: &str = "https://github.com/risan/kilat/releases/latest";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    sha256: String,
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let parts: Option<Vec<u32>> = version.split('.').map(|part| part.parse().ok()).collect();

    parts?.try_into().ok()
}

pub fn parse(text: &str) -> Option<Release> {
    let mut words = text.split_whitespace();
    let release = Release {
        version: words.next()?.to_owned(),
        sha256: words.next()?.to_ascii_lowercase(),
    };
    let is_hash = release.sha256.len() == 64 && release.sha256.bytes().all(|b| b.is_ascii_hexdigit());

    (is_hash && numbers(&release.version).is_some()).then_some(release)
}

pub fn is_newer(version: &str) -> bool {
    numbers(version) > numbers(env!("CARGO_PKG_VERSION"))
}

fn seconds_now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The time for the settings when a check is due; `last` is the time of the one before.
pub fn due(last: u64) -> Option<u64> {
    let now = seconds_now();

    // A clock that was wrong must not stop the checks.
    (now.abs_diff(last) >= DAY.as_secs()).then_some(now)
}

/// Runs the curl that is part of Windows. It knows the proxy and the certificates of the system.
fn curl(args: &[&OsStr]) -> Result<Vec<u8>> {
    let system = std::env::var_os("SystemRoot").context("Windows was not found")?;
    let output = Command::new(PathBuf::from(system).join(r"System32\curl.exe"))
        // Without the settings of the user, and never over plain HTTP.
        .args(["-q", "--proto", "=https", "--fail", "--silent", "--location"])
        .args(["--user-agent", "kilat", "--connect-timeout", "15"])
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    ensure!(
        output.status.success(),
        "GitHub did not answer, or it has no release"
    );

    Ok(output.stdout)
}

pub fn latest() -> Result<Release> {
    let text = curl(&["--max-time", "30", "--max-filesize", "1000", LATEST].map(OsStr::new))?;

    parse(&String::from_utf8_lossy(&text)).context("The answer of GitHub is not a version")
}

/// The names of the files next to the program that belong to an update.
const PREFIX: &str = "kilat-update-";
/// True when the program ends. Then no update may start to change its files.
static ENDING: Mutex<bool> = Mutex::new(false);

/// Waits until the program file is in its place, and keeps it there until the program ends.
pub fn stop() {
    *ENDING.lock().unwrap() = true;
}

/// Only one window at a time works on the files of an update. The system lifts the lock when the
/// program ends in any way.
fn lock() -> Result<File> {
    let folder = settings::folder();
    std::fs::create_dir_all(&folder)?;
    let file = File::create(folder.join("update.lock"))?;
    file.try_lock()
        .context("Another window of Kilat is installing an update")?;

    Ok(file)
}

/// Downloads a release and gives it the name of the running program, which Windows allows. The old
/// program gets another name, and a later start removes it. Returns the program to start.
pub fn install(release: &Release) -> Result<PathBuf> {
    let _lock = lock()?;
    let exe = std::env::current_exe()?;
    let time = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let name = |end| exe.with_file_name(format!("{PREFIX}{:x}-{time:x}.{end}", std::process::id()));
    let (new, old) = (name("new"), name("old"));
    File::create_new(&new).context("Kilat may not write next to its program file")?;
    let result: Result<()> = (|| {
        let url = format!("{DOWNLOADS}/v{}/kilat.exe", release.version);
        let limits = ["--max-time", "600", "--max-filesize", "100000000"].map(OsStr::new);
        curl(&[&limits[..], &[OsStr::new("--output"), new.as_ref(), url.as_ref()]].concat())?;

        // While it is open like this, nobody can write to it.
        let mut file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_DELETE.0)
            .open(&new)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        ensure!(win::sha256(&bytes)? == release.sha256, "The download is damaged");

        let ending = ENDING.lock().unwrap();
        ensure!(!*ending, "Kilat is closing");

        replace_program(&exe, &new, &old)
    })();

    if result.is_err() {
        let _ = std::fs::remove_file(&new);
    }

    result.map(|_| exe)
}

fn replace_program(exe: &Path, new: &Path, old: &Path) -> Result<()> {
    // Windows replaces a running program in one step when its file has a second name.
    if std::fs::hard_link(exe, old).is_ok() {
        if std::fs::rename(new, exe).is_ok() {
            return Ok(());
        }

        std::fs::remove_file(old)?;
    }

    std::fs::rename(exe, old)?;

    if let Err(error) = std::fs::rename(new, exe) {
        std::fs::rename(old, exe).with_context(|| format!("The program is now {}", old.display()))?;
        return Err(error.into());
    }

    Ok(())
}

/// Removes what updates left behind.
pub fn clean_up() {
    let Some(folder) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_owned))
    else {
        return;
    };

    let left = left_behind(&folder);

    // Without the lock, a download of another window may be among them.
    if !left.is_empty()
        && let Ok(_lock) = lock()
    {
        for path in left {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn left_behind(folder: &Path) -> Vec<PathBuf> {
    let is_ours = |name: &str| name.starts_with(PREFIX) && (name.ends_with(".new") || name.ends_with(".old"));

    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(is_ours))
        .map(|e| e.path())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_latest_version() {
        let hash = "AB".repeat(32);
        let release = parse(&format!("1.20.3 {hash}\r\n")).unwrap();
        assert_eq!(release.version, "1.20.3");
        assert_eq!(release.sha256, "ab".repeat(32));

        for wrong in ["", "1.2.3", "1.2 {}", "1.2.3/../x {}", "v1.2.3 {}", "<html> 404"] {
            assert_eq!(parse(&wrong.replace("{}", &hash)), None, "{wrong}");
        }

        assert_eq!(parse("1.2.3 abc"), None);
    }

    #[test]
    fn compares_versions_as_numbers() {
        assert!(is_newer("999.0.0"));
        assert!(!is_newer(env!("CARGO_PKG_VERSION")));
        assert!(!is_newer("0.0.99"));
        assert!(!is_newer("nonsense"));
        assert!(numbers("0.10.0") > numbers("0.9.9"));
    }

    #[test]
    fn checks_once_a_day() {
        let now = seconds_now();
        assert!(due(0).is_some());
        assert!(due(now - 3600).is_none());
        assert!(due(now - 90_000).is_some());
        assert!(due(now + 900_000).is_some());
    }

    #[test]
    fn the_new_program_replaces_the_running_one() {
        let dir = std::env::temp_dir().join(format!("kilat-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (exe, new) = (dir.join("kilat.exe"), dir.join("kilat-update-1.new"));
        let old = dir.join("kilat-update-1.old");
        // Windows locks the file of a program while it runs.
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let mut running = Command::new(&exe)
            .args(["--ignored", "--exact", "update::tests::waits_for_the_update"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();

        assert!(replace_program(&exe, &new, &old).is_err());
        assert!(exe.exists() && !old.exists());
        std::fs::write(&new, "new").unwrap();
        replace_program(&exe, &new, &old).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        running.kill().unwrap();
        running.wait().unwrap();

        // Files of the user stay.
        for name in ["kilat.old", "kilat.new", "kilat-update-notes.txt"] {
            std::fs::write(dir.join(name), "").unwrap();
        }

        assert_eq!(left_behind(&dir), [old]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "it is the running program of the test above"]
    fn waits_for_the_update() {
        std::thread::sleep(Duration::from_secs(20));
    }

    #[test]
    fn hashes_as_everybody_else() {
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(win::sha256(b"").unwrap(), empty);
    }
}
