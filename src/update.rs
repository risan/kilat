//! Looks for a new version once a day, and puts it in the place of the running program.

use crate::win;
use anyhow::{Context, Result, ensure};
use std::ffi::OsStr;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

/// One line: the version and the SHA-256 of its `kilat.exe`.
const LATEST: &str = "https://github.com/risan/kilat/releases/latest/download/latest.txt";
const DOWNLOADS: &str = "https://github.com/risan/kilat/releases/download";
pub const PAGE: &str = "https://github.com/risan/kilat/releases/latest";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, PartialEq)]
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

/// Downloads a release and gives it the name of the running program, which Windows allows. The old
/// program gets another name, and the next start removes it. Returns the program to start.
pub fn install(release: &Release) -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let new = exe.with_extension("new");
    let result: Result<()> = (|| {
        let url = format!("{DOWNLOADS}/v{}/kilat.exe", release.version);
        let limits = ["--max-time", "600", "--max-filesize", "100000000"].map(OsStr::new);
        curl(&[&limits[..], &[OsStr::new("--output"), new.as_ref(), url.as_ref()]].concat())?;
        let hash = win::sha256(&std::fs::read(&new)?)?;
        ensure!(hash == release.sha256, "The download is damaged");

        Ok(replace_program(&exe, &new)?)
    })();

    if result.is_err() {
        let _ = std::fs::remove_file(&new);
    }

    result.map(|_| exe)
}

fn replace_program(exe: &Path, new: &Path) -> io::Result<()> {
    let old = exe.with_extension("old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old)?;

    if let Err(error) = std::fs::rename(new, exe) {
        std::fs::rename(&old, exe)?;
        return Err(error);
    }

    Ok(())
}

/// Removes the program that an update left behind.
pub fn clean_up() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(exe.with_extension("old"));
    }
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
        let (exe, new) = (dir.join("kilat.exe"), dir.join("kilat.new"));
        // Windows locks the file of a program while it runs.
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let mut running = Command::new(&exe)
            .args(["--ignored", "--exact", "update::tests::waits_for_the_update"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();

        assert!(replace_program(&exe, &new).is_err());
        assert!(exe.exists());
        std::fs::write(&new, "new").unwrap();
        replace_program(&exe, &new).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        running.kill().unwrap();
        running.wait().unwrap();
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
