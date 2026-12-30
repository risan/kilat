//! The side bar: file tree, project search and the list of changed files.

use super::chrome::{option_buttons, replace_button};
use super::{Cursor, Input, Scroll, Ui};
use crate::app::{Action, App, Cmd, Focus, ScrollId, file_title};
use kilat_core::canvas::{Rect, mix};
use kilat_core::git::{RepoStatus, Status};
use kilat_core::search::{FileMatches, MAX_MATCHES, Query};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const ICON_FILES: char = '\u{E8B7}';
const ICON_SEARCH: char = '\u{E721}';
const ICON_CHANGES: char = '\u{E8AB}';
const ICON_CLOSED: char = '\u{E76C}';
const ICON_OPEN: char = '\u{E70D}';

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SidebarMode {
    Files,
    Search,
    Changes,
}

pub struct TreeRow {
    path: PathBuf,
    name: String,
    depth: usize,
    folder: bool,
}

/// The files and folders below `root`, with the content of the open folders.
pub fn read_tree(root: &Path, open: &HashSet<PathBuf>) -> Vec<TreeRow> {
    let mut rows = Vec::new();
    read_folder(root, 0, open, &mut rows);

    rows
}

fn read_folder(folder: &Path, depth: usize, open: &HashSet<PathBuf>, all: &mut Vec<TreeRow>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };

    let mut rows: Vec<TreeRow> = entries
        .flatten()
        .filter(|e| e.file_name() != ".git")
        .map(|e| {
            let kind = e.file_type();
            let link = kind.as_ref().is_ok_and(|k| k.is_symlink());
            let path = e.path();
            let folder = if link {
                path.is_dir()
            } else {
                kind.is_ok_and(|k| k.is_dir())
            };

            TreeRow {
                name: file_title(&path),
                path,
                depth,
                folder,
            }
        })
        .collect();
    rows.sort_by_cached_key(|r| (!r.folder, r.name.to_lowercase()));

    for row in rows {
        let below = (row.folder && open.contains(&row.path)).then(|| row.path.clone());
        all.push(row);

        if let Some(path) = below {
            read_folder(&path, depth + 1, open, all);
        }
    }
}

pub struct Sidebar {
    pub mode: SidebarMode,
    pub width: f32,
    pub scroll: Scroll,
    rows: Vec<TreeRow>,
    open: HashSet<PathBuf>,
    /// Changes with `rows` and `open` and with each reading, so that an old one can be told apart.
    tree_job: u64,
    /// The reading in the background that was asked for last.
    last_read: u64,
    selected: Option<PathBuf>,
    /// The selected row in the list of changes.
    change: Option<usize>,
    changes: usize,
    /// The colour of changed files and of the folders around them.
    marks: HashMap<PathBuf, Status>,
    /// The keyboard belongs to the rows.
    focused: bool,
    reveal: bool,
    /// The active tab changed, so the tab bar must show it.
    pub reveal_tab: bool,
    pub query: Input,
    pub replace: Input,
    pub show_replace: bool,
    /// Which files to search.
    pub filter: Input,
    pub options: Query,
    job: u64,
    cancel: Arc<AtomicBool>,
    pub searching: bool,
    error: Option<String>,
    found: Vec<FileMatches>,
    /// Index of the first row of each file in `found`. Empty when `found` has to be sorted first.
    starts: Vec<usize>,
    matches: usize,
    /// The file and the number of the match in it, or None for the file itself.
    chosen: Option<(PathBuf, Option<usize>)>,
}

impl Sidebar {
    pub fn new(width: f32) -> Self {
        Self {
            mode: SidebarMode::Files,
            width,
            scroll: Scroll::default(),
            rows: Vec::new(),
            open: HashSet::new(),
            tree_job: 0,
            last_read: 0,
            selected: None,
            change: None,
            changes: 0,
            marks: HashMap::new(),
            focused: false,
            reveal: false,
            reveal_tab: false,
            query: Input::default(),
            replace: Input::default(),
            show_replace: false,
            filter: Input::default(),
            options: Query::default(),
            job: 0,
            cancel: Arc::default(),
            searching: false,
            error: None,
            found: Vec::new(),
            starts: Vec::new(),
            matches: 0,
            chosen: None,
        }
    }

    // ---- Files

    pub fn open_root(&mut self, root: &Path) {
        self.open.clear();
        self.cancel.store(true, Ordering::Relaxed);
        // Results of the old folder that are still on their way do not count.
        self.job += 1;
        self.chosen = None;
        self.error = None;
        self.found.clear();
        self.starts.clear();
        self.matches = 0;
        self.searching = false;
        self.refresh(Some(root));
    }

    pub fn refresh(&mut self, root: Option<&Path>) {
        self.tree_job += 1;
        self.rows = root.map_or_else(Vec::new, |root| read_tree(root, &self.open));
    }

    /// What a thread needs to read the tree, and the number for `set_tree`.
    pub fn tree(&mut self) -> (u64, HashSet<PathBuf>) {
        self.tree_job += 1;
        self.last_read = self.tree_job;

        (self.tree_job, self.open.clone())
    }

    /// Whether no newer reading is on its way.
    pub fn is_last_read(&self, job: u64) -> bool {
        self.last_read == job
    }

    /// False when the folders were read again, opened or closed meanwhile.
    pub fn set_tree(&mut self, job: u64, rows: Vec<TreeRow>) -> bool {
        if job != self.tree_job {
            return false;
        }

        self.rows = rows;

        true
    }

    pub fn set_status(&mut self, status: Option<&RepoStatus>) {
        self.marks.clear();
        self.changes = status.map_or(0, |s| s.changes.len());
        self.change = self.change.filter(|c| *c < self.changes);
        let Some(status) = status else {
            return;
        };

        for change in &status.changes {
            for folder in change.path.ancestors().skip(1) {
                if self.marks.insert(folder.to_owned(), Status::Modified).is_some() || folder == status.root {
                    break;
                }
            }
        }

        for change in &status.changes {
            self.marks.insert(change.path.clone(), change.status);
        }
    }

    /// A file or folder got another path.
    pub fn moved(&mut self, from: &Path, to: &Path) {
        let new = |path: &Path| crate::app::moved_path(path, from, to).unwrap_or_else(|| path.to_owned());
        self.tree_job += 1;
        self.open = self.open.iter().map(|p| new(p)).collect();
        self.selected = self.selected.as_deref().map(new);
    }

    /// Shows a file or folder that is new here.
    pub fn select(&mut self, path: &Path) {
        self.selected = Some(path.to_owned());
        self.reveal = true;
    }

    // ---- Rows

    fn row_count(&self) -> usize {
        match self.mode {
            SidebarMode::Files => self.rows.len(),
            SidebarMode::Search => self.found.len() + self.matches,
            SidebarMode::Changes => self.changes,
        }
    }

    pub fn current(&self) -> Option<usize> {
        match self.mode {
            SidebarMode::Files => {
                let selected = self.selected.as_ref()?;

                self.rows.iter().position(|r| r.path == *selected)
            }
            SidebarMode::Search => {
                let (path, at) = self.chosen.as_ref()?;
                let file = self.found.binary_search_by(|f| f.path.cmp(path)).ok()?;

                Some(self.starts.get(file)? + at.map_or(0, |at| at + 1))
            }
            SidebarMode::Changes => self.change,
        }
    }

    pub fn set_current(&mut self, row: usize) {
        match self.mode {
            SidebarMode::Files => self.selected = self.rows.get(row).map(|r| r.path.clone()),
            SidebarMode::Search => {
                self.chosen = self
                    .match_at(row)
                    .map(|(file, at)| (self.found[file].path.clone(), at));
            }
            SidebarMode::Changes => self.change = Some(row),
        }
    }

    /// Moves the selection. False at the first row, when there is nothing above.
    pub fn step(&mut self, by: isize) -> bool {
        let Some(last) = self.row_count().checked_sub(1) else {
            return false;
        };

        self.sort_found();
        let row = match self.current() {
            Some(0) if by < 0 => return false,
            Some(row) => row.saturating_add_signed(by).min(last),
            None => 0,
        };
        self.set_current(row);
        self.reveal = true;

        true
    }

    /// Selects the first or the last row.
    pub fn go_to_end(&mut self, last: bool) {
        if let Some(row) = self.row_count().checked_sub(1) {
            self.sort_found();
            self.set_current(if last { row } else { 0 });
            self.reveal = true;
        }
    }

    /// The right arrow key opens a folder or enters it. The left one closes it, or goes to the
    /// folder around it.
    pub fn arrow(&mut self, right: bool) {
        let Some(row) = self.current().filter(|_| self.mode == SidebarMode::Files) else {
            return;
        };

        let TreeRow {
            path, folder, depth, ..
        } = &self.rows[row];

        if *folder && self.open.contains(path) != right {
            self.click_file(row);
        } else if right {
            if *folder && self.rows.get(row + 1).is_some_and(|next| next.depth > *depth) {
                self.step(1);
            }
        } else if let Some(parent) = self.rows[..row].iter().rposition(|r| r.depth < *depth) {
            self.set_current(parent);
            self.reveal = true;
        }
    }

    /// The path of a row in the tree, and whether it is a folder.
    pub fn file_at(&self, row: usize) -> Option<(PathBuf, bool)> {
        self.rows.get(row).map(|r| (r.path.clone(), r.folder))
    }

    /// The file of a row in the results.
    pub fn found_at(&self, row: usize) -> Option<PathBuf> {
        self.match_at(row).map(|(file, _)| self.found[file].path.clone())
    }

    /// Selects the file of the active tab and opens the folders around it.
    pub fn follow(&mut self, path: Option<&Path>, root: Option<&Path>) {
        self.selected = path.map(Path::to_owned);
        self.reveal = true;
        self.reveal_tab = true;

        let (Some(path), Some(root)) = (path, root) else {
            return;
        };

        if !path.starts_with(root) {
            return;
        }

        let mut added = false;

        for folder in path.ancestors().skip(1).take_while(|f| *f != root) {
            added |= self.open.insert(folder.to_owned());
        }

        if added {
            self.refresh(Some(root));
        }
    }

    /// Opens or closes a folder; returns the path when the row is a file.
    pub fn click_file(&mut self, index: usize) -> Option<PathBuf> {
        let row = self.rows.get(index)?;
        let (path, depth) = (row.path.clone(), row.depth);

        if !row.folder {
            return Some(path);
        }

        let end = index
            + 1
            + self.rows[index + 1..]
                .iter()
                .take_while(|r| r.depth > depth)
                .count();

        self.tree_job += 1;
        let mut below = Vec::new();

        if !self.open.remove(&path) {
            self.open.insert(path.clone());
            read_folder(&path, depth + 1, &self.open, &mut below);
        }

        self.rows.splice(index + 1..end, below);

        None
    }

    // ---- Search

    pub fn show_search(&mut self, text: Option<&str>) {
        self.mode = SidebarMode::Search;

        if let Some(text) = text {
            self.query.set(text);
        }

        self.query.select_all();
    }

    /// Stops the running search and prepares a new one.
    pub fn start_search(&mut self) -> Option<(u64, Query, Arc<AtomicBool>)> {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        self.job += 1;
        self.found.clear();
        self.starts.clear();
        self.matches = 0;
        self.chosen = None;
        self.error = None;
        self.searching = false;
        self.scroll.jump_to(0.0, 0.0);
        self.options.text = self.query.text.clone();
        self.options.files = self.filter.text.clone();

        if self.options.text.is_empty() {
            return None;
        }

        self.searching = true;

        Some((self.job, self.options.clone(), self.cancel.clone()))
    }

    pub fn add_found(&mut self, job: u64, found: FileMatches) {
        if job != self.job {
            return;
        }

        self.matches += found.matches.len();
        self.found.push(found);
        self.starts.clear();
    }

    /// The threads find files in any order, but the list is always sorted.
    fn sort_found(&mut self) {
        if !self.starts.is_empty() {
            return;
        }

        self.found.sort_by(|a, b| a.path.cmp(&b.path));
        let mut row = 0;

        for file in &self.found {
            self.starts.push(row);
            row += 1 + file.matches.len();
        }
    }

    pub fn search_done(&mut self, job: u64, error: Option<String>) {
        if job != self.job {
            return;
        }

        self.searching = false;
        self.error = error;
    }

    /// The files with matches, when the search is done. The error is a text for the user.
    pub fn all_found(&self) -> Result<&[FileMatches], String> {
        if self.searching || self.error.is_some() {
            return Err("Wait for the search, or search again.".to_owned());
        }

        if self.matches >= MAX_MATCHES {
            return Err("There are too many matches to replace all at once.".to_owned());
        }

        // The question before a replacement has to name what will change.
        match self.found.iter().find(|f| f.cut) {
            Some(file) => Err(format!(
                "{} has too many matches. Open it and replace them there.",
                file_title(&file.path)
            )),
            None => Ok(&self.found),
        }
    }

    pub fn match_count(&self) -> usize {
        self.matches
    }

    pub fn summary(&self) -> String {
        match &self.error {
            Some(error) => error.clone(),
            None if self.options.text.is_empty() => String::new(),
            None if self.found.is_empty() && self.searching => "Searching…".to_owned(),
            None if self.found.is_empty() => "Nothing found.".to_owned(),
            None => {
                let more = if self.matches >= MAX_MATCHES || self.found.iter().any(|f| f.cut) {
                    "at least "
                } else {
                    ""
                };
                let (matches, files) = (self.matches.min(MAX_MATCHES), self.found.len());
                format!(
                    "{more}{} in {}",
                    count(matches, "match", "matches"),
                    count(files, "file", "files")
                )
            }
        }
    }

    /// The place of a row in the results, which becomes the selected one.
    pub fn click_match(&mut self, row: usize) -> Option<(PathBuf, usize, Range<usize>)> {
        let (file, index) = self.match_at(row)?;
        self.set_current(row);
        let found = &self.found[file];
        // The name of a file leads to its first match.
        let hit = &found.matches[index.unwrap_or(0)];

        Some((found.path.clone(), hit.line, hit.range.clone()))
    }

    /// The row of the next or previous match, without the rows with file names.
    pub fn next_match(&mut self, forward: bool) -> Option<usize> {
        self.sort_found();
        self.mode = SidebarMode::Search;
        let rows = self.row_count();
        let is_match = |row: &usize| self.match_at(*row).is_some_and(|m| m.1.is_some());
        let row = match (self.current(), forward) {
            (Some(row), true) => (row + 1..rows).find(is_match),
            (Some(row), false) => (0..row).rev().find(is_match),
            (None, _) => None,
        };

        // After the last one comes the first one.
        let row = row.or_else(|| {
            if forward {
                (0..rows).find(is_match)
            } else {
                (0..rows).rev().find(is_match)
            }
        });
        self.reveal = true;

        row
    }

    /// The file in `found` that a row belongs to, and the number of the match in it.
    fn match_at(&self, row: usize) -> Option<(usize, Option<usize>)> {
        let file = self.starts.partition_point(|s| *s <= row).checked_sub(1)?;
        let index = (row - self.starts[file]).checked_sub(1);

        (index < Some(self.found[file].matches.len())).then_some((file, index))
    }
}

pub fn count(number: usize, one: &str, many: &str) -> String {
    format!("{number} {}", if number == 1 { one } else { many })
}

fn status_color(ui: &Ui, status: Status) -> u32 {
    match status {
        Status::Added => ui.theme.added,
        Status::Modified | Status::Renamed => ui.theme.modified,
        Status::Deleted | Status::Conflict => ui.theme.deleted,
    }
}

impl App {
    pub fn draw_sidebar(&mut self, area: Rect) {
        let ui_is_free = self.palette.is_none();
        let ui = &mut self.ui;
        let theme = ui.theme;
        ui.canvas.fill(area, theme.panel);
        ui.canvas
            .fill(Rect::new(area.right() - 1, area.y, 1, area.h), theme.border);
        let old = ui.canvas.push_clip(Rect::new(area.x, area.y, area.w - 1, area.h));
        let mut body = area;
        body.cut_right(1);
        let mut strip = body.cut_top(ui.px(38.0));
        strip.cut_left(ui.px(6.0));
        let size = ui.px(28.0);

        for (icon, mode, tip) in [
            (ICON_FILES, SidebarMode::Files, "Files (Ctrl+Shift+E)"),
            (
                ICON_SEARCH,
                SidebarMode::Search,
                "Search in project (Ctrl+Shift+F)",
            ),
            (ICON_CHANGES, SidebarMode::Changes, "Git changes (Ctrl+Shift+G)"),
        ] {
            let slot = strip.cut_left(size + ui.px(4.0));
            let button = Rect::new(slot.x, slot.y + (slot.h - size) / 2, size, size);
            let on = self.sidebar.mode == mode;
            ui.icon_button(button, icon, on, Action::Sidebar(mode), tip);

            if mode == SidebarMode::Changes && self.status.as_ref().is_some_and(|s| !s.changes.is_empty()) {
                let center = (
                    button.right() as f32 - 5.0 * ui.scale,
                    button.y as f32 + 6.0 * ui.scale,
                );
                ui.canvas.circle(center, 3.0 * ui.scale, theme.accent);
            }
        }

        // Behind a palette nothing has the focus.
        let focus = self.focus;
        self.sidebar.focused = ui_is_free && focus == Focus::Sidebar;
        let focus = move |on| focus == on && ui_is_free;

        match self.sidebar.mode {
            SidebarMode::Files => self.sidebar.draw_files(ui, body, self.root.is_some()),
            SidebarMode::Search => self.sidebar.draw_search(ui, body, focus, self.root.as_deref()),
            SidebarMode::Changes => {
                self.sidebar.draw_changes(ui, body, self.status.as_ref());
            }
        }

        ui.canvas.set_clip(old);
        let grip = ui.px(3.0);
        ui.hit(
            Rect::new(area.right() - grip, area.y, 2 * grip, area.h),
            Action::SidebarResize,
            Cursor::SizeH,
        );
    }
}

impl Sidebar {
    /// Calls `draw` for each visible row and makes the rows clickable.
    fn rows(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        count: usize,
        mut draw: impl FnMut(&Self, &mut Ui, usize, Rect),
    ) {
        let theme = ui.theme;
        let height = ui.px(24.0);
        self.scroll
            .set_size(area, 0.0, (count as i32 * height + ui.px(12.0)) as f64);
        let current = self.current();

        // A new file gets its row a moment later, when the folder was read again.
        if self.reveal
            && let Some(row) = current
        {
            self.reveal = false;
            let height = height as f64;
            self.scroll
                .reveal_y(row as f64 * height, (row + 1) as f64 * height, height * 2.0);
        }

        ui.animating |= self.scroll.tick(ui.now);
        let old = ui.canvas.push_clip(area);
        let first = (self.scroll.y / height as f64) as usize;
        let shown = (area.h / height) as usize + 2;

        for row in first..count.min(first + shown) {
            let y = area.y + (row as f64 * height as f64 - self.scroll.y).round() as i32;
            let rect = Rect::new(area.x, y, area.w, height);
            let hovered = ui.hit(rect.intersect(area), Action::SidebarRow(row), Cursor::Arrow);

            if current == Some(row) {
                ui.canvas.fill(rect, theme.active);

                if self.focused {
                    ui.canvas
                        .fill(Rect::new(rect.x, rect.y, ui.px(3.0), rect.h), theme.accent);
                }
            } else if hovered {
                ui.canvas.fill(rect, theme.hover);
            }

            draw(self, ui, row, rect);
        }

        ui.canvas.set_clip(old);
        self.scroll
            .draw_bars(ui, |v| Action::Scrollbar(ScrollId::Sidebar, v));
    }

    fn draw_files(&mut self, ui: &mut Ui, area: Rect, has_root: bool) {
        let theme = ui.theme;

        if !has_root {
            let button = Rect::new(
                area.x + ui.px(16.0),
                area.y + ui.px(12.0),
                area.w - ui.px(32.0),
                ui.px(30.0),
            );
            ui.text_button(button, "Open folder", true, Action::Cmd(Cmd::OpenFolder));
            return;
        }

        let font = ui.font();
        self.rows(ui, area, self.rows.len(), |this, ui, index, rect| {
            let row = &this.rows[index];
            let indent = ui.px(14.0);

            for level in 0..row.depth {
                let x = rect.x + ui.px(15.0) + level as i32 * indent;
                ui.canvas
                    .fill(Rect::new(x, rect.y, 1, rect.h), mix(theme.panel, theme.faint, 90));
            }

            let mut inner = rect;
            inner.cut_left(ui.px(8.0) + row.depth as i32 * indent);
            let arrow = inner.cut_left(ui.px(16.0));

            if row.folder {
                let icon = if this.open.contains(&row.path) {
                    ICON_OPEN
                } else {
                    ICON_CLOSED
                };
                ui.icon(arrow, icon, 8.0, theme.muted);
            } else {
                file_dot(ui, arrow, &row.name);
            }

            inner.cut_left(ui.px(4.0));
            inner.cut_right(ui.px(10.0));
            let mark = this.marks.get(&row.path);
            let color = mark.map_or(theme.text, |s| status_color(ui, *s));
            ui.label(font, inner, &row.name, color);
        });
    }

    fn draw_search(&mut self, ui: &mut Ui, area: Rect, focus: impl Fn(Focus) -> bool, root: Option<&Path>) {
        self.sort_found();
        let theme = ui.theme;
        let mut area = area;
        let pad = ui.px(10.0);
        let next_line = |ui: &Ui, area: &mut Rect| {
            let mut line = area.cut_top(ui.px(33.0));
            line.cut_bottom(ui.px(3.0));
            line.cut_right(pad);
            let arrow = line.cut_left(ui.px(20.0));

            (arrow, line)
        };
        let (arrow, mut line) = next_line(ui, &mut area);
        replace_button(ui, arrow, self.show_replace, Action::ToggleSearchReplace);
        option_buttons(ui, &mut line, &self.options, Action::SearchOption);
        line.cut_right(ui.px(4.0));
        let field = self
            .query
            .draw_boxed(ui, line, "Search in project", focus(Focus::Search));
        ui.hit(field, Action::Focus(Focus::Search), Cursor::Text);

        if self.show_replace {
            let (_, mut line) = next_line(ui, &mut area);
            let all = line.cut_right(ui.px(75.0));
            ui.text_button(all, "Replace all", false, Action::ReplaceInProject);
            line.cut_right(ui.px(4.0));
            let field = self
                .replace
                .draw_boxed(ui, line, "Replace with", focus(Focus::SearchReplace));
            ui.hit(field, Action::Focus(Focus::SearchReplace), Cursor::Text);
        }

        let (_, line) = next_line(ui, &mut area);
        let hint = "Files: *.ts, src, !dist";
        let field = self.filter.draw_boxed(ui, line, hint, focus(Focus::SearchFiles));
        ui.hit(field, Action::Focus(Focus::SearchFiles), Cursor::Text);

        let font = ui.small_font();
        let mut info = area.cut_top(ui.px(28.0));
        info.cut_left(pad);
        info.cut_right(pad);
        ui.label(font, info, &self.summary(), theme.muted);

        let code = ui
            .text
            .font(crate::text::Family::Mono, 11.5 * ui.scale, false, false);
        let label = ui.font();
        self.rows(
            ui,
            area,
            self.found.len() + self.matches,
            |this, ui, index, rect| {
                let Some((file, at)) = this.match_at(index) else {
                    return;
                };

                let found = &this.found[file];
                let mut inner = rect;
                inner.cut_right(ui.px(10.0));

                let Some(at) = at else {
                    inner.cut_left(ui.px(10.0));
                    let name = file_title(&found.path);
                    let x = ui.label(label, inner, &name, theme.text);
                    let folder = found
                        .path
                        .parent()
                        .and_then(|p| p.strip_prefix(root?).ok())
                        .and_then(Path::to_str);
                    inner.cut_left(x as i32 - inner.x + ui.px(8.0));
                    ui.label(font, inner, folder.unwrap_or(""), theme.muted);
                    return;
                };

                let hit = &found.matches[at];
                inner.cut_left(ui.px(24.0));
                let old = ui.canvas.push_clip(inner);
                let baseline = ui.text.baseline(code, inner.y, inner.h);
                let x = inner.x as f32;
                // A match far to the right moves the text, so that it is visible.
                let before = &hit.preview[..hit.in_preview.start.min(hit.preview.len())];
                let end = hit.in_preview.end.min(hit.preview.len());
                let width = ui.text.width(code, &hit.preview[..end]);
                let x = x - (width - inner.w as f32 * 0.8).max(0.0);
                let from = x + ui.text.width(code, before);
                let mark = Rect::new(
                    from as i32,
                    inner.y + ui.px(3.0),
                    (x + width - from) as i32,
                    inner.h - ui.px(6.0),
                );
                ui.canvas.fill(mark, theme.found);
                ui.text
                    .draw(&mut ui.canvas, code, x, baseline, &hit.preview, theme.muted);
                ui.canvas.set_clip(old);
            },
        );
    }

    fn draw_changes(&mut self, ui: &mut Ui, area: Rect, status: Option<&RepoStatus>) {
        let theme = ui.theme;
        let mut area = area;
        let (font, small) = (ui.font(), ui.small_font());
        let mut info = area.cut_top(ui.px(28.0));
        info.cut_left(ui.px(10.0));
        let changes = status.map_or(&[][..], |s| &s.changes);
        let text = match status {
            None => "This folder has no git repository.".to_owned(),
            Some(s) if s.changes.is_empty() => format!("No changes on {}", s.branch),
            Some(s) => format!("{} changed on {}", s.changes.len(), s.branch),
        };
        ui.label(small, info, &text, theme.muted);
        let root = status.map(|s| s.root.as_path());

        self.rows(ui, area, changes.len(), |_, ui, index, rect| {
            let change = &changes[index];

            let mut inner = rect;
            inner.cut_left(ui.px(10.0));
            inner.cut_right(ui.px(10.0));
            let letter = match change.status {
                Status::Modified => "M",
                Status::Added => "A",
                Status::Deleted => "D",
                Status::Renamed => "R",
                Status::Conflict => "!",
            };
            let badge = inner.cut_right(ui.px(14.0));
            let color = status_color(ui, change.status);
            ui.label(small, badge, letter, color);
            let x = ui.label(font, inner, &file_title(&change.path), theme.text);
            inner.cut_left(x as i32 - inner.x + ui.px(8.0));
            let folder = change
                .path
                .parent()
                .and_then(|p| p.strip_prefix(root?).ok())
                .and_then(Path::to_str);
            ui.label(small, inner, folder.unwrap_or(""), theme.muted);
        });
    }
}

/// A small dot in the colour of the file type.
fn file_dot(ui: &mut Ui, rect: Rect, name: &str) {
    let kind = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let color = match kind.as_str() {
        "js" | "jsx" | "mjs" | "cjs" => 0xFFE8C547,
        "ts" | "tsx" | "mts" => 0xFF4A90E2,
        "php" => 0xFF8A8FD0,
        "go" => 0xFF45B8D8,
        "rs" => 0xFFD8855A,
        "py" => 0xFF5A9BD0,
        "c" | "h" | "cpp" | "cc" | "hpp" | "java" | "kt" | "swift" => 0xFF6C9BD9,
        "cs" | "tf" => 0xFF9A7BD8,
        "rb" => 0xFFD0524A,
        "html" | "htm" => 0xFFE4704A,
        "css" | "scss" | "less" => 0xFFB07CE0,
        "vue" => 0xFF4DBA87,
        "md" => 0xFF8FA3B8,
        "json" | "toml" | "yaml" | "yml" => 0xFFB8A06A,
        "csv" | "tsv" | "xls" | "xlsx" => 0xFF3FA66B,
        "doc" | "docx" => 0xFF4478D0,
        _ => ui.theme.faint,
    };
    let center = (
        rect.x as f32 + rect.w as f32 / 2.0,
        rect.y as f32 + rect.h as f32 / 2.0,
    );
    ui.canvas.circle(center, 2.8 * ui.scale, color);
}
