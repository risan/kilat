//! Context menus, and changes to files and folders from the side bar.

use super::*;
use crate::ui::menu::{Menu, MenuItem};
use std::collections::HashMap;
use std::path::Component;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileOp {
    NewFile,
    NewFolder,
    Rename,
    Delete,
}

/// The path of something in `from` after `from` became `to`.
pub fn moved_path(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let inside = path.strip_prefix(from).ok()?;

    // Joining nothing would add a slash.
    Some(if inside.as_os_str().is_empty() {
        to.to_owned()
    } else {
        to.join(inside)
    })
}

/// A name for a new file, which may also name new folders around it.
fn is_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['<', '>', ':', '"', '|', '?', '*'])
        && Path::new(name)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

impl App {
    /// The right mouse button.
    pub fn right_click(&mut self, x: i32, y: i32) {
        self.mouse_leave();
        self.ui.mouse = (x, y);

        if self.modal.is_some() || self.palette.is_some() {
            return;
        }

        self.menu = None;
        let action = self.hit_at(x, y).map(|h| h.action.clone());
        let over_sidebar = self.is_over_sidebar(x) && y >= self.title_height();
        let groups = match action {
            Some(Action::View) => {
                self.focus = Focus::View;
                let ui = &mut self.ui;

                // The menu is about the place under the mouse, or about the selection there.
                match self.tabs.get_mut(self.active).map(|t| &mut t.view) {
                    Some(View::Editor(editor)) => {
                        let at = editor.offset_at(ui, x, y);
                        let selected = |s: &Sel| !s.is_empty() && s.range().contains(&at);

                        if !editor.buffer.sels().iter().any(selected) {
                            editor.buffer.set_caret(at);
                        }
                    }
                    Some(View::Grid(grid)) => {
                        if !grid.right_click(ui, x, y) {
                            self.show_notice();
                            return;
                        }
                    }
                    _ => {}
                }

                self.view_menu()
            }
            Some(Action::SelectTab(index) | Action::CloseTab(index)) => {
                self.select_tab(index);
                Self::tab_menu()
            }
            Some(Action::SidebarRow(row)) => {
                self.sidebar.set_current(row);
                self.focus = Focus::Sidebar;
                self.row_menu(row)
            }
            None | Some(Action::Nothing) if over_sidebar && self.sidebar.mode == SidebarMode::Files => {
                self.root.as_deref().map_or_else(Vec::new, Self::folder_menu)
            }
            _ => Vec::new(),
        };
        self.show_menu((x, y), groups);
    }

    /// The menu key, for the thing that has the focus.
    pub(super) fn menu_key(&mut self) {
        let (groups, place) = match self.focus {
            Focus::Sidebar => {
                let Some(row) = self.sidebar.current() else {
                    return;
                };

                let hit = self.ui.hits.iter().find(|h| h.action == Action::SidebarRow(row));
                let place = hit.map_or(Rect::default(), |h| h.rect);

                (self.row_menu(row), place)
            }
            _ => (self.view_menu(), self.ui.caret_rect),
        };
        self.show_menu((place.x + place.w.min(60), place.bottom()), groups);

        if let Some(menu) = &mut self.menu {
            menu.selected = Some(0);
        }
    }

    fn show_menu(&mut self, at: (i32, i32), groups: Vec<Vec<MenuItem>>) {
        self.menu = (!groups.is_empty()).then_some(Menu {
            at,
            groups,
            selected: None,
        });
        self.redraw();
    }

    fn view_menu(&self) -> Vec<Vec<MenuItem>> {
        let items = |list: &[Cmd]| list.iter().map(|c| MenuItem::cmd(*c)).collect::<Vec<_>>();

        match self.tab().map(|t| (&t.view, t.path.is_some())) {
            Some((View::Editor(_), has_file)) => {
                let mut groups = vec![
                    items(&[Cmd::GoToDefinition, Cmd::GoToSymbol]),
                    items(&[Cmd::Cut, Cmd::Copy, Cmd::Paste]),
                    items(&[Cmd::SelectAllOccurrences, Cmd::ToggleComment]),
                ];

                if has_file {
                    groups.push(items(&[Cmd::ShowDiff, Cmd::ShowInExplorer]));
                }

                groups
            }
            Some((View::Grid(grid), _)) => {
                let mut edit = vec![Cmd::Copy, Cmd::SelectAll];
                let mut file = vec![Cmd::ShowInExplorer];

                if grid.is_editable() {
                    edit.insert(1, Cmd::Paste);
                }

                if !grid.is_workbook() {
                    file.insert(0, Cmd::OpenAsText);
                }

                vec![items(&edit), items(&file)]
            }
            Some((View::Doc(_), _)) => {
                vec![items(&[Cmd::Copy, Cmd::SelectAll]), items(&[Cmd::ShowInExplorer])]
            }
            _ => Vec::new(),
        }
    }

    fn tab_menu() -> Vec<Vec<MenuItem>> {
        let items = |list: &[Cmd]| list.iter().map(|c| MenuItem::cmd(*c)).collect::<Vec<_>>();

        vec![
            items(&[Cmd::CloseTab, Cmd::CloseOthers, Cmd::CloseAll]),
            items(&[Cmd::CopyPath, Cmd::CopyRelativePath, Cmd::ShowInExplorer]),
            items(&[Cmd::ShowDiff]),
        ]
    }

    fn folder_menu(folder: &Path) -> Vec<Vec<MenuItem>> {
        let file = |name, op| MenuItem::new(name, Action::File(op, folder.to_owned()));

        vec![vec![
            file("New file…", FileOp::NewFile),
            file("New folder…", FileOp::NewFolder),
        ]]
    }

    fn row_menu(&self, row: usize) -> Vec<Vec<MenuItem>> {
        let path_items = |path: &Path| {
            vec![
                MenuItem::new("Copy path", Action::CopyPath(path.to_owned(), false)),
                MenuItem::new("Copy relative path", Action::CopyPath(path.to_owned(), true)),
                MenuItem::new("Show in Explorer", Action::Show(path.to_owned())),
            ]
        };

        match self.sidebar.mode {
            SidebarMode::Files => {
                let Some((path, is_folder)) = self.sidebar.file_at(row) else {
                    return Vec::new();
                };

                let folder = if is_folder {
                    &path
                } else {
                    path.parent().unwrap_or(&path)
                };
                let mut groups = Self::folder_menu(folder);
                groups.push(vec![
                    MenuItem::new("Rename…", Action::File(FileOp::Rename, path.clone())).with_keys("F2"),
                    MenuItem::new("Delete…", Action::File(FileOp::Delete, path.clone())).with_keys("Del"),
                ]);
                groups.push(path_items(&path));

                groups
            }
            SidebarMode::Search => self
                .sidebar
                .found_at(row)
                .map_or_else(Vec::new, |path| vec![path_items(&path)]),
            SidebarMode::Changes => {
                let Some(change) = self.status.as_ref().and_then(|s| s.changes.get(row)) else {
                    return Vec::new();
                };

                let mut first = vec![MenuItem::new("Show changes", Action::ShowChanges(change.clone()))];

                if change.status != Status::Deleted {
                    first.push(MenuItem::new("Open file", Action::Open(change.path.clone())));
                }

                vec![first, path_items(&change.path)]
            }
        }
    }

    pub(super) fn copy_path(&mut self, path: &Path, relative: bool) {
        let root = self.root.as_deref().filter(|_| relative);
        let shown = root.and_then(|r| path.strip_prefix(r).ok()).unwrap_or(path);

        if self.window.set_clipboard(&shown.display().to_string()) {
            self.say("The path was copied.");
        } else {
            self.check_copy(false);
        }
    }

    /// Asks for what is still missing: a name, or a yes.
    pub(super) fn start_file_op(&mut self, op: FileOp, path: PathBuf) {
        let name = file_title(&path);

        match op {
            FileOp::NewFile => {
                self.palette = Some(Palette::name(format!("New file in {name}"), "", op, path));
            }
            FileOp::NewFolder => {
                self.palette = Some(Palette::name(format!("New folder in {name}"), "", op, path));
            }
            FileOp::Rename => {
                self.palette = Some(Palette::name(format!("Rename {name}"), &name, op, path));
            }
            FileOp::Delete => {
                let text = if Window::can_recycle(&path) {
                    "You can restore it from the Recycle Bin."
                } else {
                    "This place has no Recycle Bin, so it is gone for good."
                };

                match Identity::of(&path) {
                    Ok(now) => self.deleting = Some((path, now)),
                    Err(error) => {
                        self.show_error("That was not deleted", &error.to_string());
                        return;
                    }
                }

                self.ask(
                    &format!("Delete {name}?"),
                    text,
                    vec![("Delete", ModalAction::Delete), ("Cancel", ModalAction::Cancel)],
                );
            }
        }
    }

    pub(super) fn finish_file_op(&mut self, op: FileOp, path: &Path, name: &str) {
        let name = name.trim();

        if !is_name(name) {
            self.show_error(
                "This name is not possible",
                "Windows does not allow such a name for a file.",
            );
            return;
        }

        let result = match op {
            FileOp::NewFile => self.create(&path.join(name), false),
            FileOp::NewFolder => self.create(&path.join(name), true),
            FileOp::Rename => self.rename(path, &path.with_file_name(name)),
            FileOp::Delete => Ok(()),
        };

        if let Err(error) = result {
            self.show_error("That did not work", &error.to_string());
        }
    }

    fn create(&mut self, path: &Path, folder: bool) -> io::Result<()> {
        self.check_place(path, None)?;

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        if folder {
            std::fs::create_dir(path)?;
        } else {
            File::create_new(path)?;
            self.open(path, None);
        }

        self.sidebar.follow(Some(path), self.root.as_deref());
        self.disk_changed();

        Ok(())
    }

    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        if from == to {
            return Ok(());
        }

        self.check_free(from)?;
        self.check_place(to, None)?;

        files::rename(from, to)?;

        for index in 0..self.tabs.len() {
            let first_line = self.first_line(index);
            let tab = &mut self.tabs[index];
            let Some(path) = tab.path.as_deref().and_then(|p| moved_path(p, from, to)) else {
                continue;
            };

            if !tab.is_diff {
                tab.title = file_title(&path);
            }

            tab.base_wanted = true;
            tab.path = Some(path.clone());

            match &mut tab.view {
                View::Editor(editor) => {
                    let lang = Lang::detect(&path, &first_line);

                    if lang != editor.lang() {
                        editor.set_lang(lang);
                    }
                }
                View::Loading | View::Grid(_) if !tab.is_diff => self.load_tab(index),
                _ => {}
            }
        }

        let places = self
            .back
            .iter_mut()
            .chain(&mut self.forward)
            .map(|place| &mut place.0);

        for path in places.chain(&mut self.closed) {
            if let Some(new) = moved_path(path, from, to) {
                *path = new;
            }
        }

        self.sidebar.moved(from, to);
        self.sidebar.select(to);
        self.search_again();
        let title = self.tab().map(|t| t.title.clone());
        self.window.set_title(title.as_deref());
        self.disk_changed();

        Ok(())
    }

    /// An error when a file must not get this path. `own` is the tab that is being saved.
    pub(super) fn check_place(&self, path: &Path, own: Option<u64>) -> io::Result<()> {
        if self.removing.as_ref().is_some_and(|gone| path.starts_with(gone)) {
            return Err(io::Error::other("This place is being deleted."));
        }

        // Its file may be gone, but its text would have the same path.
        let is_taken = |t: &Tab| {
            !t.is_diff && Some(t.id) != own && t.path.as_deref().is_some_and(|p| p.starts_with(path))
        };

        match self.tabs.iter().find(|t| is_taken(t)) {
            Some(tab) => Err(io::Error::other(format!(
                "{} is open in a tab. Close that tab first.",
                tab.title
            ))),
            None => Ok(()),
        }
    }

    /// The results name files that may have another path now.
    fn search_again(&mut self) {
        if self.sidebar.match_count() > 0 {
            self.start_search();
        }
    }

    /// An error while other work needs the files in a folder.
    fn check_free(&self, path: &Path) -> io::Result<()> {
        let inside = |t: &Tab| t.path.as_deref().is_some_and(|p| p.starts_with(path));
        let is_changed = |t: &Tab| matches!(&t.view, View::Grid(g) if g.is_dirty());
        // It may be saved to another place than the path of the tab.
        let is_saving = |t: &Tab| matches!(&t.view, View::Grid(g) if g.is_saving());

        if self.is_changing() || self.tabs.iter().any(is_saving) {
            return Err(io::Error::other("Wait until the other files are changed."));
        }

        // A table with changes reads the rest of its rows from the file.
        if self.tabs.iter().any(|t| inside(t) && is_changed(t)) {
            return Err(io::Error::other("Save the open table first."));
        }

        Ok(())
    }

    pub(super) fn delete(&mut self) {
        let Some((path, wanted)) = self.deleting.take() else {
            return;
        };

        if let Err(error) = self.check_free(&path) {
            self.show_error("That was not deleted", &error.to_string());
            return;
        }

        self.removing = Some(path.clone());
        let (window, proxy, changing) = (self.window, self.proxy.clone(), self.changing.clone());
        spawn("delete", move || {
            let result = match Identity::of(&path) {
                Ok(now) if now == wanted => window.delete(&path),
                Ok(_) => Err(anyhow::anyhow!("Another program changed it.")),
                Err(error) => Err(error.into()),
            };
            drop(changing);
            proxy.send(Msg::Deleted(path, result));
        });
    }

    pub(super) fn deleted(&mut self, path: &Path, result: Result<()>) {
        self.removing = None;

        match result {
            // Unsaved text stays open.
            Ok(()) => {
                let is_gone = |t: &Tab| {
                    let path = t.path.as_deref().filter(|p| p.starts_with(path));

                    path.is_some_and(files::is_gone)
                };
                let gone: Vec<u64> = self.tabs.iter().filter(|t| is_gone(t)).map(|t| t.id).collect();
                self.close_tabs(|tab| gone.contains(&tab.id));

                let is_there = |p: &Path| !p.starts_with(path) || !files::is_gone(p);
                self.closed.retain(|p| is_there(p));
                self.back.retain(|place| is_there(&place.0));
                self.forward.retain(|place| is_there(&place.0));
                self.search_again();
            }
            Err(error) => self.show_error("That was not deleted", &format!("{error:#}")),
        }

        self.disk_changed();
        self.go_on_quitting();
    }

    /// The window waited for the end of a change.
    fn go_on_quitting(&mut self) {
        if self.quitting && self.modal.is_none() {
            self.try_quit();
        }
    }

    /// Kilat itself changed files.
    pub(super) fn disk_changed(&mut self) {
        self.refresh_tree();
        self.refresh_status();
        self.redraw();
    }

    /// Reads the folders in the tree again, in the background.
    pub(super) fn refresh_tree(&mut self) {
        let Some(root) = self.root.clone() else {
            return;
        };

        let (job, open) = self.sidebar.tree();
        let proxy = self.proxy.clone();
        spawn("tree", move || {
            let rows = read_tree(&root, &open);
            proxy.send(Msg::Tree(root, job, rows));
        });
    }

    pub(super) fn tree_read(&mut self, root: &Path, job: u64, rows: Vec<TreeRow>) {
        if self.root.as_deref() != Some(root) {
            return;
        }

        if self.sidebar.set_tree(job, rows) {
            // The rows moved, so a click means nothing before they are drawn again.
            self.ui.hits.clear();
        } else if self.sidebar.is_last_read(job) {
            self.refresh_tree();
        }
    }

    /// After a switch back to Kilat: files, folders and git may have changed.
    pub fn check_disk(&mut self) {
        let mut files = Vec::new();

        for tab in &mut self.tabs {
            tab.base_wanted = true;
            files.extend(tab.path.clone().filter(|_| tab.follows_disk()));
        }

        let proxy = self.proxy.clone();
        spawn("stamps", move || {
            let stamps = files
                .into_iter()
                .filter_map(|path| Some((path.clone(), Stamp::of(&path)?)));
            proxy.send(Msg::Stamps(stamps.collect()));
        });
        self.disk_changed();
    }

    pub(super) fn compare_stamps(&mut self, stamps: &HashMap<PathBuf, Stamp>) {
        for index in 0..self.tabs.len() {
            let tab = &self.tabs[index];
            let Some(path) = tab.path.as_ref().filter(|_| tab.follows_disk()) else {
                continue;
            };

            let changed = stamps.get(path).is_some_and(|s| tab.disk != Some(*s));

            // Looks again, because Kilat may have saved the file meanwhile.
            if changed && Stamp::of(path).is_some_and(|now| tab.disk != Some(now)) {
                self.reload(index);
            }
        }
    }

    // ---- Replace in project

    /// Asks before many files change.
    pub(super) fn ask_replace(&mut self) {
        if self.is_changing() {
            self.say("Wait until the other files are changed.");
            return;
        }

        let files = match self.sidebar.all_found() {
            Ok(files) => files.to_vec(),
            Err(reason) => {
                self.say(&reason);
                return;
            }
        };

        if files.is_empty() {
            self.say("Nothing found.");
            return;
        }

        // Files of the last session that were not shown yet: their text has to change in the tab.
        for index in 0..self.tabs.len() {
            let tab = &self.tabs[index];

            if matches!(tab.view, View::Waiting) && files.iter().any(|f| tab.path.as_ref() == Some(&f.path)) {
                self.load_tab(index);
            }
        }

        let matches = count(self.sidebar.match_count(), "match", "matches");
        let title = format!("Replace {matches} in {}?", count(files.len(), "file", "files"));
        self.plan = Plan::new(&self.sidebar.options, self.sidebar.replace.text.clone(), files);

        if self.plan.is_none() {
            self.say("This pattern works for a search, but not for a replacement.");
            return;
        }

        self.ask(
            &title,
            "Text that is open in a tab changes there, where you can undo and save. \
             The other files change on the disk, and Kilat cannot undo that.",
            vec![
                ("Replace all", ModalAction::ReplaceInProject),
                ("Cancel", ModalAction::Cancel),
            ],
        );
    }

    pub(super) fn replace_in_project(&mut self) {
        let Some(plan) = self.plan.take() else {
            return;
        };

        let mut done = Replaced::default();
        let mut closed = Vec::new();

        for (index, file) in plan.files.iter().enumerate() {
            let mut tabs = self.tabs.iter_mut().filter(|t| !t.is_diff);
            let tab = tabs.find(|t| t.path.as_ref() == Some(&file.path));

            match tab.map(|t| &mut t.view) {
                Some(View::Editor(editor)) => {
                    let edits = plan.edits(&editor.buffer.text(), editor.buffer.eol, file);

                    if let Ok(edits) = edits {
                        editor.buffer.apply_around(edits);
                        done.add(file);
                    } else {
                        done.failed.push(file.path.clone());
                    }
                }
                // A table has no undo for a change of its file, and other tabs still read theirs.
                Some(_) => done.failed.push(file.path.clone()),
                None => closed.push(index),
            }
        }

        let (proxy, changing) = (self.proxy.clone(), self.changing.clone());
        spawn("replace", move || {
            for file in closed.into_iter().map(|index| &plan.files[index]) {
                match plan.replace_in_file(file) {
                    Ok(()) => done.add(file),
                    Err(_) => done.failed.push(file.path.clone()),
                }
            }

            drop(changing);
            proxy.send(Msg::Replaced(done));
        });
    }

    pub(super) fn replaced(&mut self, done: Replaced) {
        let matches = count(done.matches, "match", "matches");
        let files = count(done.files, "file", "files");
        let text = format!("Replaced {matches} in {files}.");

        if done.failed.is_empty() {
            self.say(&text);
        } else {
            let names: Vec<String> = done.failed.iter().take(5).map(|p| file_title(p)).collect();
            let more = done.failed.len() - names.len();
            let more = if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            };
            let names = names.join(", ");
            self.show_error(
                "Some files did not change",
                &format!(
                    "{text} Not changed: {names}{more}. They are open as a table, cannot be written, \
                     or changed after the search."
                ),
            );
        }

        self.check_disk();
        self.start_search();
        self.go_on_quitting();
    }
}

/// What a replacement in many files did.
#[derive(Default)]
pub struct Replaced {
    matches: usize,
    files: usize,
    failed: Vec<PathBuf>,
}

impl Replaced {
    fn add(&mut self, file: &FileMatches) {
        self.matches += file.matches.len();
        self.files += 1;
    }
}
