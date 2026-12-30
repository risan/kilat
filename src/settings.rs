//! Settings and the last session, in a plain text file: one `key=value` per line.

use kilat_core::files::Expect;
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
    pub sidebar: bool,
    pub sidebar_width: f32,
    pub folder: Option<PathBuf>,
    pub files: Vec<PathBuf>,
    pub active: usize,
    /// x, y, width, height, and 1 when maximized.
    pub window: Option<[i32; 5]>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            font: String::new(),
            font_size: FONT_SIZE,
            wrap: false,
            sidebar: true,
            sidebar_width: 250.0,
            folder: None,
            files: Vec::new(),
            active: 0,
            window: None,
        }
    }
}

/// The folder for everything Kilat keeps about itself.
pub fn folder() -> PathBuf {
    std::env::var_os("KILAT_DATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(|p| Path::new(&p).join("Kilat")))
        .unwrap_or_else(|| PathBuf::from("."))
}

impl Settings {
    pub fn load() -> Self {
        let text = std::fs::read_to_string(folder().join("settings.txt")).unwrap_or_default();
        let mut settings = Self::default();

        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let on = value == "1";

            match key.trim() {
                "theme" => settings.theme = value.trim().to_owned(),
                "font" => settings.font = value.trim().to_owned(),
                "font_size" => {
                    settings.font_size = value.trim().parse().unwrap_or(FONT_SIZE).clamp(7.0, 40.0)
                }
                "wrap" => settings.wrap = on,
                "sidebar" => settings.sidebar = on,
                "sidebar_width" => {
                    settings.sidebar_width = value.trim().parse::<f32>().unwrap_or(250.0).clamp(160.0, 700.0)
                }
                "folder" => settings.folder = Some(value.into()),
                "file" => settings.files.push(value.into()),
                "active" => settings.active = value.parse().unwrap_or(0),
                "window" => {
                    let parts: Vec<i32> = value.split(',').filter_map(|p| p.trim().parse().ok()).collect();
                    settings.window = parts.try_into().ok();
                }
                _ => {}
            }
        }

        settings
    }

    /// False when the settings could not be written.
    pub fn save(&self) -> bool {
        let mut text = format!(
            "theme={}\nfont={}\nfont_size={}\nwrap={}\nsidebar={}\nsidebar_width={}\nactive={}\n",
            self.theme,
            self.font,
            self.font_size,
            self.wrap as u8,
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

        for file in self.files.iter().filter_map(|f| f.to_str()) {
            text.push_str(&format!("file={file}\n"));
        }

        let folder = folder();
        let _ = std::fs::create_dir_all(&folder);

        kilat_core::files::write(&folder.join("settings.txt"), Expect::Anything, text.as_bytes()).is_ok()
    }

    pub fn is_dark(&self) -> bool {
        match self.theme.as_str() {
            "dark" => true,
            "light" => false,
            _ => crate::win::system_is_dark(),
        }
    }
}
