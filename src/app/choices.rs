//! Lists to choose from, the settings, and the update to a new version.

use super::*;
use crate::ui::palette::Choice;
use crate::update;
use encoding_rs::*;
use kilat_core::buffer::decode_as;

const DOWNLOADING: &str = "Downloading the new version…";

impl App {
    fn choose(&mut self, hint: &str, choices: Vec<Choice>) {
        self.palette = Some(Palette::choices(hint, choices));
    }

    /// Without the folder that is open now.
    pub(super) fn recent_folders(&self) -> Vec<PathBuf> {
        let mut folders = self.settings.recent.clone();
        folders.retain(|f| Some(f) != self.root.as_ref());

        folders
    }

    pub(super) fn choose_recent(&mut self) {
        let choices: Vec<Choice> = self
            .recent_folders()
            .iter()
            .map(|folder| Choice {
                name: file_title(folder),
                detail: folder
                    .parent()
                    .map_or_else(String::new, |p| p.display().to_string()),
                action: Action::OpenFolder(folder.clone()),
            })
            .chain([Choice {
                name: "Open another folder…".into(),
                detail: "Ctrl+K".into(),
                action: Action::Cmd(Cmd::OpenFolder),
            }])
            .collect();
        self.choose("Open a recent folder", choices);
    }

    /// The lists for the text file of the active tab.
    pub(super) fn choose_for_file(&mut self, cmd: Cmd) {
        let has_file = self.tab().is_some_and(|t| t.path.is_some());
        let Some(editor) = self.editor() else {
            return;
        };

        let choice = |name: &str, now: bool, action: Action| Choice {
            name: name.to_owned(),
            detail: if now { "Now" } else { "" }.to_owned(),
            action,
        };
        let buffer = &editor.buffer;
        let (hint, choices) = match cmd {
            Cmd::ChangeLanguage => {
                let mut langs = Lang::ALL.to_vec();
                langs.sort_by_key(|l| l.name().to_lowercase());
                let choices = langs
                    .into_iter()
                    .map(|l| choice(l.name(), l == editor.lang(), Action::SetLang(l)))
                    .collect();

                ("Colours for which language?", choices)
            }
            Cmd::ChangeEol => {
                let choices = [("LF (Linux, macOS)", "\n"), ("CRLF (Windows)", "\r\n")]
                    .map(|(name, eol)| choice(name, buffer.eol == eol, Action::SetEol(eol)));

                ("Line endings", choices.into())
            }
            Cmd::ChangeEncoding => {
                let mut choices: Vec<Choice> = [
                    ("Save as UTF-8", UTF_8, false),
                    ("Save as UTF-8 with BOM", UTF_8, true),
                    ("Save as UTF-16 LE", UTF_16LE, true),
                    ("Save as Windows-1252 (Western Europe)", WINDOWS_1252, false),
                ]
                .map(|(name, encoding, bom)| {
                    let now = buffer.encoding == encoding && buffer.bom == bom;

                    choice(name, now, Action::SetEncoding(encoding, bom))
                })
                .into();

                if has_file {
                    choices.extend(
                        [
                            ("Read again as UTF-8", UTF_8),
                            ("Read again as Windows-1250 (Central Europe)", WINDOWS_1250),
                            ("Read again as Windows-1251 (Cyrillic)", WINDOWS_1251),
                            ("Read again as Windows-1252 (Western Europe)", WINDOWS_1252),
                            ("Read again as Shift JIS (Japanese)", SHIFT_JIS),
                            ("Read again as GBK (Simplified Chinese)", GBK),
                            ("Read again as Big5 (Traditional Chinese)", BIG5),
                            ("Read again as EUC-KR (Korean)", EUC_KR),
                        ]
                        .map(|(name, encoding)| choice(name, false, Action::ReadAs(encoding))),
                    );
                }

                ("Encoding", choices)
            }
            _ => {
                let mut choices: Vec<Choice> = [
                    ("Tabs", "\t"),
                    ("2 spaces", "  "),
                    ("4 spaces", "    "),
                    ("8 spaces", "        "),
                ]
                .map(|(name, indent)| choice(name, buffer.indent == indent, Action::SetIndent(indent)))
                .into();
                choices.extend([2, 4, 8].map(|width| {
                    let name = format!("Show tabs {width} columns wide");

                    choice(&name, buffer.tab_width == width, Action::SetTabWidth(width))
                }));

                ("Indentation of this file", choices)
            }
        };
        self.choose(hint, choices);
    }

    /// Reads the file again with an encoding that Kilat did not guess.
    pub(super) fn read_as(&mut self, encoding: &'static Encoding) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };

        let (View::Editor(editor), Some(path)) = (&mut tab.view, &tab.path) else {
            return;
        };

        if editor.buffer.is_dirty() {
            self.say("Save the file first.");
            return;
        }

        match read_text(path) {
            Ok((stamp, Some(bytes))) => match decode_as(&bytes, encoding) {
                Some((text, bom)) => {
                    editor.buffer.reload(&text, encoding, bom);
                    tab.disk = stamp;
                }
                None => self.say(&format!(
                    "This file is not {}: a save would change some of its bytes.",
                    encoding.name()
                )),
            },
            _ => self.say("The file could not be read."),
        }
    }

    pub(super) fn set_tab_width(&mut self, width: usize) {
        self.settings.tab_width = width;

        for tab in &mut self.tabs {
            if let View::Editor(editor) = &mut tab.view {
                editor.buffer.tab_width = width;
                // Lines may break at other places now.
                editor.set_wrap(editor.wraps());
            }
        }
    }

    pub(super) fn open_settings(&mut self) {
        let path = files::real_case(&crate::settings::path());

        // The file has to show what counts now. While it is open here, it is up to the user.
        if !self.tabs.iter().any(|t| t.path.as_ref() == Some(&path)) && !self.save_preferences() {
            self.say("The settings could not be written.");
            return;
        }

        self.open(&path, None);
    }

    /// Writes changed settings, and takes over those that another window or the user changed.
    fn save_preferences(&mut self) -> bool {
        let wrap = self.settings.wrap;
        let is_written = self.settings.save_preferences();
        self.apply_settings(wrap);

        is_written
    }

    /// The user changed the settings by hand.
    pub(super) fn reload_settings(&mut self) {
        let new = match Settings::read() {
            Ok(new) => new.unwrap_or_default().0,
            Err(_) => {
                self.say("The settings cannot be read, so the old ones stay. Save the file as UTF-8.");
                return;
            }
        };
        let wrap = self.settings.wrap;
        self.settings.sidebar = new.sidebar;
        self.settings.sidebar_width = new.sidebar_width;
        self.sidebar.width = new.sidebar_width;
        self.settings.take_preferences(new);
        self.apply_settings(wrap);
    }

    fn apply_settings(&mut self, old_wrap: bool) {
        let wrap = self.settings.wrap;

        for tab in &mut self.tabs {
            if let View::Editor(editor) = &mut tab.view
                && wrap != old_wrap
            {
                editor.set_wrap(wrap || matches!(editor.lang(), Lang::Markdown | Lang::Plain));
            }
        }

        self.ui.text.mono_family = self.settings.font.clone();
        self.set_tab_width(self.settings.tab_width);
        self.zoom(self.settings.font_size);
        self.apply_theme();
    }

    // ---- Updates

    /// Asks GitHub for the newest version: once a day, or when the user wants to know.
    pub fn check_for_update(&mut self, by_user: bool) {
        // Tests never use the network.
        if self.window.is_script() {
            return;
        }

        if !by_user {
            if !self.settings.updates || update::due(self.settings.update_checked).is_none() {
                return;
            }

            // Another window may have checked meanwhile, or the user switched the check off there.
            if !self.save_preferences() {
                return;
            }

            let due = update::due(self.settings.update_checked);
            let Some(now) = due.filter(|_| self.settings.updates) else {
                return;
            };

            self.settings.update_checked = now;

            if !self.save_preferences() || !self.settings.updates {
                return;
            }
        }

        let proxy = self.proxy.clone();
        spawn("update", move || {
            proxy.send(Msg::Latest(by_user, update::latest()));
        });
    }

    pub(super) fn latest_known(&mut self, by_user: bool, result: Result<update::Release>) {
        match result {
            Ok(release) => {
                let version = release.version.clone();
                let is_newer = update::is_newer(&version);
                self.release = is_newer.then_some(release);

                if by_user && is_newer {
                    self.offer_release(true);
                } else if by_user {
                    self.say(&format!(
                        "Kilat {} is the newest version.",
                        env!("CARGO_PKG_VERSION")
                    ));
                } else if is_newer && self.settings.update_found != version {
                    self.say(&format!("Kilat {version} is available."));
                }

                self.settings.update_found = version;
            }
            Err(error) if by_user => {
                self.show_error("No answer about new versions", &format!("{error:#}."));
            }
            // The next day brings the next try.
            Err(_) => {}
        }
    }

    pub(super) fn offer_update(&mut self) {
        if self.restart.is_some() {
            self.ask(
                "The new version is ready",
                "It runs from the next start on. Your open files come back.",
                vec![
                    ("Restart now", ModalAction::Restart),
                    ("Later", ModalAction::Cancel),
                ],
            );
            return;
        }

        if self.installing {
            self.say(DOWNLOADING);
            return;
        }

        if self.release.is_some() {
            self.offer_release(false);
        } else {
            // Known from the last session, so the details are missing.
            self.check_for_update(true);
        }
    }

    /// `later` is for an answer that took a while.
    fn offer_release(&mut self, later: bool) {
        let Some(release) = self.release.clone().filter(|_| !self.installing) else {
            return;
        };

        let title = format!("Kilat {} is available", release.version);
        let text = format!(
            "You have {}. Kilat downloads the new version and replaces its program file.",
            env!("CARGO_PKG_VERSION")
        );
        let buttons = vec![
            ("Update now", ModalAction::Update(release)),
            ("What is new", ModalAction::ShowRelease),
            ("Later", ModalAction::Cancel),
        ];

        if later {
            self.ask_later(&title, &text, buttons);
        } else {
            self.ask(&title, &text, buttons);
        }
    }

    pub(super) fn install_update(&mut self, release: update::Release) {
        // Tests never use the network.
        if self.window.is_script() || self.installing || self.restart.is_some() {
            return;
        }

        self.release = None;
        self.installing = true;
        self.say(DOWNLOADING);
        let proxy = self.proxy.clone();
        spawn("install", move || {
            let result = update::install(&release);
            proxy.send(Msg::Installed(release, result));
        });
    }

    pub(super) fn installed(&mut self, release: update::Release, result: Result<PathBuf>) {
        self.installing = false;

        match result {
            // No question here: it would take the keys from somebody who is typing.
            Ok(exe) => {
                self.restart = Some(exe);
                self.say("The new version is ready. It runs from the next start on.");
            }
            Err(error) => {
                self.release = Some(release);
                self.ask_later(
                    "Kilat could not update itself",
                    &format!("{error:#}. You can download the new version yourself."),
                    vec![
                        ("Open the download page", ModalAction::ShowRelease),
                        ("Cancel", ModalAction::Cancel),
                    ],
                );
            }
        }
    }
}
