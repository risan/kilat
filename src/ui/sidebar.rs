//! The side bar: file tree, project search and the list of changed files.

use super::chrome::toggle_button;
use super::{Cursor, Input, Scroll, Ui};
use crate::app::{Action, App, Cmd, Focus, ScrollId, SearchOption, file_title};
use kilat_core::canvas::{Rect, mix};
use kilat_core::git::{RepoStatus, Status};
use kilat_core::search::{FileMatches, MAX_MATCHES, Query};
use std::collections::HashSet;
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

struct TreeRow {
    path: PathBuf,
    name: String,
    depth: usize,
    folder: bool,
}

pub struct Sidebar {
    pub mode: SidebarMode,
    pub width: f32,
    pub scroll: Scroll,
    rows: Vec<TreeRow>,
    open: HashSet<PathBuf>,
    selected: Option<PathBuf>,
    reveal: bool,
    /// The active tab changed, so the tab bar must show it.
    pub reveal_tab: bool,
    pub query: Input,
    options: Query,
    job: u64,
    cancel: Arc<AtomicBool>,
    pub searching: bool,
    error: Option<String>,
    found: Vec<FileMatches>,
    /// Index of the first row of each file in `found`.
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
            selected: None,
            reveal: false,
            reveal_tab: false,
            query: Input::default(),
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
        self.rows.clear();

        if let Some(root) = root {
            self.read_folder(root, 0);
        }
    }

    fn read_folder(&mut self, folder: &Path, depth: usize) {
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
            let open = row.folder && self.open.contains(&row.path);
            let path = row.path.clone();
            self.rows.push(row);

            if open {
                self.read_folder(&path, depth + 1);
            }
        }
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

        if self.open.remove(&path) {
            self.rows.drain(index + 1..end);
        } else {
            self.open.insert(path.clone());
            let below = self.rows.split_off(index + 1);
            self.read_folder(&path, depth + 1);
            self.rows.extend(below);
        }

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

    pub fn toggle(&mut self, option: SearchOption) {
        let flag = match option {
            SearchOption::Case => &mut self.options.case,
            SearchOption::Word => &mut self.options.word,
            SearchOption::Regex => &mut self.options.regex,
        };
        *flag = !*flag;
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

        self.starts.push(self.found.len() + self.matches);
        self.matches += found.matches.len();
        self.found.push(found);
    }

    pub fn search_done(&mut self, job: u64, error: Option<String>) {
        if job != self.job {
            return;
        }

        self.searching = false;
        self.error = error;
        // The threads finish in any order; the final list is sorted.
        self.found.sort_by(|a, b| a.path.cmp(&b.path));
        self.starts.clear();
        let mut row = 0;

        for file in &self.found {
            self.starts.push(row);
            row += 1 + file.matches.len();
        }
    }

    pub fn summary(&self) -> String {
        match &self.error {
            Some(_) => "This is not a valid pattern.".to_owned(),
            None if self.options.text.is_empty() => String::new(),
            None if self.found.is_empty() && self.searching => "Searching…".to_owned(),
            None if self.found.is_empty() => "Nothing found.".to_owned(),
            None => {
                let more = if self.matches >= MAX_MATCHES || self.found.iter().any(|f| f.cut) {
                    "more than "
                } else {
                    ""
                };
                format!(
                    "{more}{} matches in {} files",
                    self.matches.min(MAX_MATCHES),
                    self.found.len()
                )
            }
        }
    }

    pub fn click_match(&mut self, row: usize) -> Option<(PathBuf, usize, Range<usize>)> {
        let (file, index) = self.match_at(row)?;
        let found = &self.found[file];
        self.chosen = Some((found.path.clone(), index));
        // The name of a file leads to its first match.
        let hit = &found.matches[index.unwrap_or(0)];

        Some((found.path.clone(), hit.line, hit.range.clone()))
    }

    /// The file in `found` that a row belongs to, and the number of the match in it.
    fn match_at(&self, row: usize) -> Option<(usize, Option<usize>)> {
        let file = self.starts.partition_point(|s| *s <= row).checked_sub(1)?;
        let index = (row - self.starts[file]).checked_sub(1);

        (index < Some(self.found[file].matches.len())).then_some((file, index))
    }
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

        for (icon, mode) in [
            (ICON_FILES, SidebarMode::Files),
            (ICON_SEARCH, SidebarMode::Search),
            (ICON_CHANGES, SidebarMode::Changes),
        ] {
            let slot = strip.cut_left(size + ui.px(4.0));
            let button = Rect::new(slot.x, slot.y + (slot.h - size) / 2, size, size);
            ui.icon_button(button, icon, self.sidebar.mode == mode, Action::Sidebar(mode));

            if mode == SidebarMode::Changes && self.status.as_ref().is_some_and(|s| !s.changes.is_empty()) {
                let center = (
                    button.right() as f32 - 5.0 * ui.scale,
                    button.y as f32 + 6.0 * ui.scale,
                );
                ui.canvas.circle(center, 3.0 * ui.scale, theme.accent);
            }
        }

        match self.sidebar.mode {
            SidebarMode::Files => {
                self.sidebar
                    .draw_files(ui, body, self.root.is_some(), self.status.as_ref())
            }
            SidebarMode::Search => {
                let focused = self.focus == Focus::Search && self.palette.is_none();
                self.sidebar.draw_search(ui, body, focused, self.root.as_deref());
            }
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
        mut draw: impl FnMut(&Self, &mut Ui, usize, Rect, bool),
    ) {
        let height = ui.px(24.0);
        self.scroll
            .set_size(area, 0.0, (count as i32 * height + ui.px(12.0)) as f64);
        ui.animating |= self.scroll.tick(ui.now);
        let old = ui.canvas.push_clip(area);
        let first = (self.scroll.y / height as f64) as usize;
        let shown = (area.h / height) as usize + 2;

        for row in first..count.min(first + shown) {
            let y = area.y + (row as f64 * height as f64 - self.scroll.y).round() as i32;
            let rect = Rect::new(area.x, y, area.w, height);
            let hovered = ui.hit(rect.intersect(area), Action::SidebarRow(row), Cursor::Arrow);
            draw(self, ui, row, rect, hovered);
        }

        ui.canvas.set_clip(old);
        self.scroll
            .draw_bars(ui, |v| Action::Scrollbar(ScrollId::Sidebar, v));
    }

    fn draw_files(&mut self, ui: &mut Ui, area: Rect, has_root: bool, status: Option<&RepoStatus>) {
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

        if std::mem::take(&mut self.reveal)
            && let Some(row) = self
                .rows
                .iter()
                .position(|r| Some(&r.path) == self.selected.as_ref())
        {
            let height = ui.px(24.0) as f64;
            self.scroll
                .set_size(area, 0.0, self.rows.len() as f64 * height + ui.px(12.0) as f64);
            self.scroll
                .reveal_y(row as f64 * height, (row + 1) as f64 * height, height * 2.0);
        }

        let font = ui.font();
        self.rows(ui, area, self.rows.len(), |this, ui, index, rect, hovered| {
            let row = &this.rows[index];
            let selected = this.selected.as_ref() == Some(&row.path);

            if selected || hovered {
                ui.canvas
                    .fill(rect, if selected { theme.active } else { theme.hover });
            }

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
            let changed = status.and_then(|s| {
                if row.folder {
                    let inside = s.changes.iter().any(|c| c.path.starts_with(&row.path));
                    return inside.then_some(Status::Modified);
                }

                s.changes.iter().find(|c| c.path == row.path).map(|c| c.status)
            });
            let color = changed.map_or(theme.text, |s| status_color(ui, s));
            ui.label(font, inner, &row.name, color);
        });
    }

    fn draw_search(&mut self, ui: &mut Ui, area: Rect, focused: bool, root: Option<&Path>) {
        let theme = ui.theme;
        let mut area = area;
        let pad = ui.px(10.0);
        let mut line = area.cut_top(ui.px(30.0));
        line.cut_left(pad);
        line.cut_right(pad);
        let options = &self.options;
        let flags = [
            (".*", options.regex, SearchOption::Regex),
            ("W", options.word, SearchOption::Word),
            ("Aa", options.case, SearchOption::Case),
        ];

        for (name, on, option) in flags {
            let button = line.cut_right(ui.px(24.0));
            toggle_button(ui, button, name, on, Action::SearchOption(option));
        }

        line.cut_right(ui.px(4.0));
        let field = self.query.draw_boxed(ui, line, "Search in project", focused);
        ui.hit(field, Action::Focus(Focus::Search), Cursor::Text);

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
            |this, ui, index, rect, hovered| {
                let Some((file, at)) = this.match_at(index) else {
                    return;
                };

                let found = &this.found[file];
                let chosen = this.chosen.as_ref();

                if hovered || chosen.is_some_and(|c| c.0 == found.path && c.1 == at) {
                    let color = if hovered { theme.hover } else { theme.active };
                    ui.canvas.fill(rect, color);
                }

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
                    ui.label(font, inner, folder.unwrap_or(""), theme.faint);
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

        self.rows(ui, area, changes.len(), |_, ui, index, rect, hovered| {
            let change = &changes[index];

            if hovered {
                ui.canvas.fill(rect, theme.hover);
            }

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
            ui.label(small, inner, folder.unwrap_or(""), theme.faint);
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
