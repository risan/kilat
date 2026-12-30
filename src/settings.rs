//! Settings and the last session, in a plain text file: one `key=value` per line.

use encoding_rs::{Encoding, UTF_8};
use kilat_core::files::{self, Expect, Stamp};
use std::io;
use std::path::{Path, PathBuf};

pub const FONT_SIZE: f32 = 13.5;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// "system", "dark" or "light".
    pub theme: String,
    /// Empty for the default font.
    pub font: String,
    pub font_size: f32,
    pub wrap: bool,
    /// The columns that a tab takes.
    pub tab_width: usize,
    /// Whether to look for a new version once a day.
    pub updates: bool,
    /// When that was done last, in seconds since 1970, and the version that was found.
    pub update_checked: u64,
    pub update_found: String,
    pub sidebar: bool,
    pub sidebar_width: f32,
    pub folder: Option<PathBuf>,
    /// The folders that were open before, the last one first.
    pub recent: Vec<PathBuf>,
    pub files: Vec<PathBuf>,
    pub active: usize,
    /// x, y, width, height, and 1 when maximized.
    pub window: Option<[i32; 5]>,
    /// What the file said when it was read or written last, to see what changed here since then.
    base: Option<Box<Settings>>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            font: String::new(),
            font_size: FONT_SIZE,
            wrap: false,
            tab_width: 4,
            updates: true,
            update_checked: 0,
            update_found: String::new(),
            sidebar: true,
            sidebar_width: 250.0,
            folder: None,
            recent: Vec::new(),
            files: Vec::new(),
            active: 0,
            window: None,
            base: None,
        }
    }
}

/// Copies the settings that are not about one window, where `$when` is true for the two values.
macro_rules! copy_preferences {
    ($from:expr => $to:expr, $when:expr) => {
        copy_preferences!($from => $to, $when, theme font font_size wrap tab_width updates update_checked update_found)
    };
    ($from:expr => $to:expr, $when:expr, $($name:ident)*) => {
        $(if $when.$name != $from.$name {
            $to.$name = $from.$name.clone();
        })*
    };
}

pub fn path() -> PathBuf {
    folder().join("settings.txt")
}

/// The folder for everything Kilat keeps about itself.
pub fn folder() -> PathBuf {
    std::env::var_os("KILAT_DATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(|p| Path::new(&p).join("Kilat")))
        .unwrap_or_else(|| PathBuf::from("."))
}

impl Settings {
    /// The settings for a new window.
    pub fn load() -> Self {
        Self::read().ok().flatten().unwrap_or_default().0
    }

    /// The settings in the file, and its version. None when there is no file. An error when it cannot
    /// be read: then nothing may take its place.
    pub fn read() -> io::Result<Option<(Self, Option<Stamp>)>> {
        // Before the text, so that a write in between is a conflict later.
        let stamp = Stamp::of(&path());

        match std::fs::read(path()) {
            Ok(bytes) => Ok(Some((Self::parse(&bytes)?, stamp))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn parse(bytes: &[u8]) -> io::Result<Self> {
        let (encoding, mark) = Encoding::for_bom(bytes).unwrap_or((UTF_8, 0));
        let text = encoding
            .decode_without_bom_handling_and_without_replacement(&bytes[mark..])
            .ok_or(io::ErrorKind::InvalidData)?;
        let mut settings = Self::default();

        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let on = value.trim() == "1";

            match key.trim() {
                "theme" => settings.theme = value.trim().to_owned(),
                "font" => settings.font = value.trim().to_owned(),
                "font_size" => {
                    settings.font_size = value.trim().parse().unwrap_or(FONT_SIZE).clamp(7.0, 40.0)
                }
                "wrap" => settings.wrap = on,
                "tab_width" => settings.tab_width = value.trim().parse().unwrap_or(4).clamp(1, 16),
                "updates" => settings.updates = on,
                "update_checked" => settings.update_checked = value.trim().parse().unwrap_or(0),
                "update_found" => settings.update_found = value.trim().to_owned(),
                "sidebar" => settings.sidebar = on,
                "sidebar_width" => {
                    settings.sidebar_width = value.trim().parse::<f32>().unwrap_or(250.0).clamp(160.0, 700.0)
                }
                "folder" => settings.folder = Some(value.into()),
                "recent" => settings.recent.push(value.into()),
                "file" => settings.files.push(value.into()),
                "active" => settings.active = value.parse().unwrap_or(0),
                "window" => {
                    let parts: Vec<i32> = value.split(',').filter_map(|p| p.trim().parse().ok()).collect();
                    settings.window = parts.try_into().ok();
                }
                _ => {}
            }
        }

        settings.base = Some(Box::new(settings.clone()));

        Ok(settings)
    }

    /// Takes over everything that is not about one window.
    pub fn take_preferences(&mut self, new: Settings) {
        copy_preferences!(new => self, self);
        self.base = Some(Box::new(Settings { base: None, ..new }));
    }

    /// Writes the preferences only: the session in the file may be the one of another window. False
    /// when the settings could not be written.
    pub fn save_preferences(&mut self) -> bool {
        self.store(false)
    }

    /// Writes everything. False when the settings could not be written.
    pub fn save(&mut self) -> bool {
        self.store(true)
    }

    fn store(&mut self, session: bool) -> bool {
        // Another window can write between the read and the write. Then this starts again.
        for _ in 0..20 {
            let Ok(now) = Self::read() else {
                return false;
            };

            let (mut new, stamp) = match now {
                Some((mut new, stamp)) => {
                    let base = self.base.as_deref().cloned().unwrap_or_default();
                    copy_preferences!(self => new, base);
                    (new, stamp)
                }
                // Without a file there is nothing to merge with.
                None => (self.clone(), None),
            };

            if session {
                let mut whole = self.clone();
                whole.take_preferences(new);
                new = whole;
            }

            match new.write(Expect::Version(stamp)) {
                Ok(()) => {
                    self.take_preferences(new);
                    return true;
                }
                Err(error) if files::is_conflict(&error) => {}
                Err(_) => return false,
            }
        }

        false
    }

    /// A folder was opened.
    pub fn remember_folder(&mut self, folder: &Path) {
        self.recent.retain(|f| f != folder);
        self.recent.insert(0, folder.to_owned());
        self.recent.truncate(10);
    }

    fn write(&self, expect: Expect) -> io::Result<()> {
        let mut text = format!(
            "theme={}\nfont={}\nfont_size={}\nwrap={}\ntab_width={}\nupdates={}\nupdate_checked={}\n\
             update_found={}\nsidebar={}\nsidebar_width={}\nactive={}\n",
            self.theme,
            self.font,
            self.font_size,
            self.wrap as u8,
            self.tab_width,
            self.updates as u8,
            self.update_checked,
            self.update_found,
            self.sidebar as u8,
            self.sidebar_width,
            self.active
        );

        if let Some([x, y, w, h, max]) = self.window {
            text.push_str(&format!("window={x},{y},{w},{h},{max}\n"));
        }

        if let Some(folder) = self.folder.as_ref().and_then(|f| f.to_str()) {
            text.push_str(&format!("folder={folder}\n"));
        }

        for folder in self.recent.iter().filter_map(|f| f.to_str()) {
            text.push_str(&format!("recent={folder}\n"));
        }

        for file in self.files.iter().filter_map(|f| f.to_str()) {
            text.push_str(&format!("file={file}\n"));
        }

        let _ = std::fs::create_dir_all(folder());

        files::write(&path(), expect, text.as_bytes()).map(|_| ())
    }

    pub fn is_dark(&self) -> bool {
        match self.theme.as_str() {
            "dark" => true,
            "light" => false,
            _ => crate::win::system_is_dark(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_encoding_that_the_editor_writes() {
        let utf16: Vec<u8> = "\u{feff}updates=0\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();

        for bytes in [&utf16[..], b"\xEF\xBB\xBFupdates=0\n", b"updates=0"] {
            assert!(!Settings::parse(bytes).unwrap().updates);
        }

        assert!(Settings::parse(b"updates=0\nfolder=\xE9").is_err());
    }

    #[test]
    fn a_window_changes_only_what_the_user_changed_there() {
        let mut settings = Settings::default();
        let mut new = settings.clone();
        new.updates = false;
        new.files.push("a".into());
        settings.take_preferences(new);
        // The session belongs to the window.
        assert!(!settings.updates && settings.files.is_empty());

        settings.theme = "light".into();
        let base = settings.base.clone().unwrap();
        // Another window changed two settings, and one of them was changed here too.
        let mut disk = Settings {
            theme: "dark".into(),
            wrap: true,
            ..Settings::default()
        };
        copy_preferences!(settings => disk, base);
        assert_eq!(
            (disk.theme.as_str(), disk.wrap, disk.updates),
            ("light", true, true)
        );
    }
}
