//! The state of the window: tabs, side bar, palette, and what every command does.

mod choices;
mod tree;

pub use tree::{FileOp, moved_path};

use crate::settings::Settings;
use crate::text::TextEngine;
use crate::theme::{DARK, LIGHT};
use crate::ui::chrome::{FindBar, Modal};
use crate::ui::diff::DiffView;
use crate::ui::doc::DocView;
use crate::ui::editor::{Editor, Vertical};
use crate::ui::grid::{Grid, GridMove};
use crate::ui::menu::Menu;
use crate::ui::palette::{Palette, PaletteKind};
use crate::ui::sidebar::{Sidebar, SidebarMode, TreeRow, count, read_tree};
use crate::ui::{Cursor, EditKey, Input, Mods, Scroll, Ui};
use crate::update::Release;
use crate::win::Window;
use anyhow::{Context, Result, bail};
use crop::Rope;
use encoding_rs::Encoding;
use kilat_core::buffer::{Buffer, MAX_CARETS, Motion, Sel, Spot};
use kilat_core::canvas::{Canvas, Rect};
use kilat_core::definition::{self, Location};
use kilat_core::files::{self, Expect, Identity, Stamp};
use kilat_core::git::{self, Change, HeadFile, Hunk, MAX_COMPARED, RepoStatus, Status};
use kilat_core::office::sheet::{SheetEvent, Workbook};
use kilat_core::office::word::{self, Document};
use kilat_core::rows::{CellPos, Format, RowFile};
use kilat_core::search::{self, FileMatches, Plan, Replacer, SearchOption};
use kilat_core::syntax::Lang;
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// Larger text files open read-only, straight from the disk.
const MAX_EDITABLE: u64 = 128 << 20;
/// Smaller files load at once, larger ones in the background.
const LOAD_NOW: u64 = 2 << 20;
/// The shortest thumb of a scroll bar.
pub const MIN_THUMB: f32 = 28.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    NewFile,
    OpenFile,
    OpenFolder,
    OpenRecent,
    Save,
    SaveAs,
    CloseTab,
    CloseOthers,
    CloseAll,
    ReopenTab,
    NextTab,
    PreviousTab,
    QuickOpen,
    Commands,
    GoToLine,
    GoToSymbol,
    Find,
    Replace,
    FindNext,
    FindPrevious,
    ProjectSearch,
    ProjectReplace,
    NextResult,
    PreviousResult,
    ShowFiles,
    ShowChanges,
    ToggleSidebar,
    GoToDefinition,
    Back,
    Forward,
    NextChange,
    PreviousChange,
    ShowDiff,
    ToggleComment,
    SelectNext,
    SelectAllOccurrences,
    SelectLine,
    CaretAbove,
    CaretBelow,
    MoveLineUp,
    MoveLineDown,
    Duplicate,
    DuplicateAbove,
    DeleteLine,
    JoinLines,
    SortLines,
    TrimSpaces,
    UpperCase,
    LowerCase,
    GoToBracket,
    ChangeLanguage,
    ChangeEol,
    ChangeEncoding,
    ChangeIndent,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    ToggleWrap,
    ToggleTheme,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    OpenAsText,
    ShowInExplorer,
    CopyPath,
    CopyRelativePath,
    OpenSettings,
    CheckForUpdate,
    /// Offers the new version that is known already.
    Update,
    Quit,
}

/// Every command with its name in the palette and its keys.
pub const COMMANDS: &[(Cmd, &str, &str)] = &[
    (Cmd::QuickOpen, "Go to file", "Ctrl+P"),
    (Cmd::Commands, "Show all commands", "Ctrl+Shift+P"),
    (Cmd::OpenFolder, "Open folder", "Ctrl+K"),
    (Cmd::OpenRecent, "Open recent folder", "Ctrl+R"),
    (Cmd::OpenFile, "Open file", "Ctrl+O"),
    (Cmd::NewFile, "New file", "Ctrl+N"),
    (Cmd::Save, "Save", "Ctrl+S"),
    (Cmd::SaveAs, "Save as", "Ctrl+Shift+S"),
    (Cmd::CloseTab, "Close tab", "Ctrl+W"),
    (Cmd::CloseOthers, "Close other tabs", ""),
    (Cmd::CloseAll, "Close all tabs", ""),
    (Cmd::ReopenTab, "Reopen closed tab", "Ctrl+Shift+T"),
    (Cmd::NextTab, "Next tab", "Ctrl+Tab"),
    (Cmd::PreviousTab, "Previous tab", "Ctrl+Shift+Tab"),
    (Cmd::ProjectSearch, "Search in project", "Ctrl+Shift+F"),
    (Cmd::ProjectReplace, "Replace in project", "Ctrl+Shift+H"),
    (Cmd::NextResult, "Next search result", "F4"),
    (Cmd::PreviousResult, "Previous search result", "Shift+F4"),
    (Cmd::Find, "Find", "Ctrl+F"),
    (Cmd::Replace, "Replace", "Ctrl+H"),
    (Cmd::FindNext, "Find next", "F3"),
    (Cmd::FindPrevious, "Find previous", "Shift+F3"),
    (Cmd::GoToDefinition, "Go to definition", "F12"),
    (Cmd::GoToSymbol, "Go to symbol in file", "Ctrl+Shift+O"),
    (Cmd::GoToLine, "Go to line", "Ctrl+G"),
    (Cmd::GoToBracket, "Go to matching bracket", "Ctrl+Shift+\\"),
    (Cmd::Back, "Go back", "Alt+Left"),
    (Cmd::Forward, "Go forward", "Alt+Right"),
    (Cmd::ShowDiff, "Show changes of this file", "Alt+D"),
    (Cmd::NextChange, "Next change", "F7"),
    (Cmd::PreviousChange, "Previous change", "Shift+F7"),
    (Cmd::ShowFiles, "Show files", "Ctrl+Shift+E"),
    (Cmd::ShowChanges, "Show git changes", "Ctrl+Shift+G"),
    (Cmd::ToggleSidebar, "Show or hide the side bar", "Ctrl+B"),
    (Cmd::ToggleComment, "Toggle comment", "Ctrl+/"),
    (Cmd::SelectNext, "Select next occurrence", "Ctrl+D"),
    (
        Cmd::SelectAllOccurrences,
        "Select all occurrences",
        "Ctrl+Shift+L",
    ),
    (Cmd::SelectLine, "Select line", "Ctrl+L"),
    (Cmd::CaretAbove, "Add caret above", "Ctrl+Alt+Up"),
    (Cmd::CaretBelow, "Add caret below", "Ctrl+Alt+Down"),
    (Cmd::MoveLineUp, "Move line up", "Alt+Up"),
    (Cmd::MoveLineDown, "Move line down", "Alt+Down"),
    (Cmd::Duplicate, "Duplicate line", "Ctrl+Shift+D"),
    (Cmd::DuplicateAbove, "Duplicate line above", "Shift+Alt+Up"),
    (Cmd::DeleteLine, "Delete line", "Ctrl+Shift+K"),
    (Cmd::JoinLines, "Join lines", "Ctrl+J"),
    (Cmd::SortLines, "Sort lines", ""),
    (Cmd::TrimSpaces, "Remove spaces at line ends", ""),
    (Cmd::UpperCase, "Change to upper case", ""),
    (Cmd::LowerCase, "Change to lower case", ""),
    (Cmd::Undo, "Undo", "Ctrl+Z"),
    (Cmd::Redo, "Redo", "Ctrl+Y"),
    (Cmd::Cut, "Cut", "Ctrl+X"),
    (Cmd::Copy, "Copy", "Ctrl+C"),
    (Cmd::Paste, "Paste", "Ctrl+V"),
    (Cmd::SelectAll, "Select all", "Ctrl+A"),
    (Cmd::ToggleWrap, "Wrap long lines", "Alt+Z"),
    (Cmd::ChangeLanguage, "Change language", ""),
    (Cmd::ChangeEol, "Change line endings", ""),
    (Cmd::ChangeEncoding, "Change encoding", ""),
    (Cmd::ChangeIndent, "Change indentation", ""),
    (Cmd::ToggleTheme, "Switch between light and dark", ""),
    (Cmd::ZoomIn, "Larger text", "Ctrl+="),
    (Cmd::ZoomOut, "Smaller text", "Ctrl+-"),
    (Cmd::ZoomReset, "Normal text size", "Ctrl+0"),
    (Cmd::OpenAsText, "Open this table as text", ""),
    (Cmd::ShowInExplorer, "Show in Explorer", ""),
    (Cmd::CopyPath, "Copy path", ""),
    (Cmd::CopyRelativePath, "Copy relative path", ""),
    (Cmd::OpenSettings, "Open settings", ""),
    (Cmd::CheckForUpdate, "Check for a new version", ""),
    (Cmd::Quit, "Quit", "Alt+F4"),
];

fn shortcut(key: VIRTUAL_KEY, mods: Mods) -> Option<Cmd> {
    let Mods { ctrl, shift, alt } = mods;

    Some(match (ctrl, shift, alt, key) {
        (true, false, false, VK_P) => Cmd::QuickOpen,
        (true, true, false, VK_P) | (false, false, false, VK_F1) => Cmd::Commands,
        (true, false, false, VK_K) => Cmd::OpenFolder,
        (true, false, false, VK_R) => Cmd::OpenRecent,
        (true, false, false, VK_O) => Cmd::OpenFile,
        (true, false, false, VK_N) => Cmd::NewFile,
        (true, false, false, VK_S) => Cmd::Save,
        (true, true, false, VK_S) => Cmd::SaveAs,
        (true, false, false, VK_W | VK_F4) => Cmd::CloseTab,
        (true, true, false, VK_T) => Cmd::ReopenTab,
        (true, false, false, VK_TAB | VK_NEXT) => Cmd::NextTab,
        (true, true, false, VK_TAB) | (true, false, false, VK_PRIOR) => Cmd::PreviousTab,
        (true, true, false, VK_F) => Cmd::ProjectSearch,
        (true, true, false, VK_H) => Cmd::ProjectReplace,
        (false, false, false, VK_F4) => Cmd::NextResult,
        (false, true, false, VK_F4) => Cmd::PreviousResult,
        (true, false, false, VK_F) => Cmd::Find,
        (true, false, false, VK_H) => Cmd::Replace,
        (false, false, false, VK_F3) => Cmd::FindNext,
        (false, true, false, VK_F3) => Cmd::FindPrevious,
        (false, false, false, VK_F12) => Cmd::GoToDefinition,
        (true, true, false, VK_O) => Cmd::GoToSymbol,
        (true, false, false, VK_G) => Cmd::GoToLine,
        (true, true, false, VK_OEM_5) => Cmd::GoToBracket,
        (false, false, true, VK_LEFT) => Cmd::Back,
        (false, false, true, VK_RIGHT) => Cmd::Forward,
        (false, false, true, VK_D) => Cmd::ShowDiff,
        (false, false, false, VK_F7) => Cmd::NextChange,
        (false, true, false, VK_F7) => Cmd::PreviousChange,
        (true, true, false, VK_E) => Cmd::ShowFiles,
        (true, true, false, VK_G) => Cmd::ShowChanges,
        (true, false, false, VK_B) => Cmd::ToggleSidebar,
        (true, false, false, VK_OEM_2) => Cmd::ToggleComment,
        (true, false, false, VK_D) => Cmd::SelectNext,
        (true, true, false, VK_L) => Cmd::SelectAllOccurrences,
        (true, false, false, VK_L) => Cmd::SelectLine,
        (true, false, true, VK_UP) => Cmd::CaretAbove,
        (true, false, true, VK_DOWN) => Cmd::CaretBelow,
        (false, false, true, VK_UP) => Cmd::MoveLineUp,
        (false, false, true, VK_DOWN) => Cmd::MoveLineDown,
        (true, true, false, VK_D) | (false, true, true, VK_DOWN) => Cmd::Duplicate,
        (false, true, true, VK_UP) => Cmd::DuplicateAbove,
        (true, false, false, VK_J) => Cmd::JoinLines,
        (true, true, false, VK_K) => Cmd::DeleteLine,
        (true, false, false, VK_Z) => Cmd::Undo,
        (true, false, false, VK_Y) | (true, true, false, VK_Z) => Cmd::Redo,
        (true, false, false, VK_X) => Cmd::Cut,
        (true, false, false, VK_C | VK_INSERT) => Cmd::Copy,
        (true, false, false, VK_V) | (false, true, false, VK_INSERT) => Cmd::Paste,
        (true, false, false, VK_A) => Cmd::SelectAll,
        (false, false, true, VK_Z) => Cmd::ToggleWrap,
        (true, _, false, VK_OEM_PLUS | VK_ADD) => Cmd::ZoomIn,
        (true, _, false, VK_OEM_MINUS | VK_SUBTRACT) => Cmd::ZoomOut,
        (true, false, false, VK_0 | VK_NUMPAD0) => Cmd::ZoomReset,
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScrollId {
    View,
    Sidebar,
    Palette,
}

/// What a click does. Views register these while they draw.
#[derive(Clone, PartialEq, Debug)]
pub enum Action {
    /// Swallows the click.
    Nothing,
    Cmd(Cmd),
    /// The mouse belongs to the active view.
    View,
    SelectTab(usize),
    CloseTab(usize),
    Minimize,
    Maximize,
    Close,
    Sidebar(SidebarMode),
    SidebarRow(usize),
    SidebarResize,
    PaletteRow(usize),
    ClosePalette,
    ModalButton(usize),
    Focus(Focus),
    SearchOption(SearchOption),
    FindOption(SearchOption),
    ReplaceOne,
    ReplaceAll,
    CloseFind,
    ToggleReplace,
    FindInSelection,
    ToggleSearchReplace,
    ReplaceInProject,
    MenuRow(usize),
    CloseMenu,
    OpenFolder(PathBuf),
    Open(PathBuf),
    Show(PathBuf),
    ShowChanges(Change),
    /// The flag is for the path from the open folder.
    CopyPath(PathBuf, bool),
    /// The path is the file to change, or the folder for something new.
    File(FileOp, PathBuf),
    SetLang(Lang),
    SetEol(&'static str),
    SetEncoding(&'static Encoding, bool),
    ReadAs(&'static Encoding),
    SetIndent(&'static str),
    SetTabWidth(usize),
    Scrollbar(ScrollId, bool),
    Sheet(usize),
    /// Shows the names of other sheets: 1 to the right, -1 to the left.
    ScrollSheets(i32),
    ColumnResize(usize),
    OpenDiffFile,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    View,
    /// The rows of the side bar.
    Sidebar,
    Search,
    SearchReplace,
    SearchFiles,
    Find,
    Replace,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ModalAction {
    Cancel,
    Dismiss,
    SaveAndClose(u64),
    DiscardAndClose(u64),
    Save(u64, SaveRequest),
    Reload(u64),
    Delete,
    ReplaceInProject,
    Update(Release),
    ShowRelease,
    Restart,
}

/// How to save, with what the user already said yes to.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct SaveRequest {
    /// Save under a new name.
    ask_name: bool,
    to_utf8: bool,
    /// This version of the file may be replaced.
    overwrite: Option<Stamp>,
}

enum Drag {
    View,
    Input(Focus, Rect),
    Scrollbar(ScrollId, bool, (i32, i32)),
    Sidebar,
    Column(usize, i32),
    /// The id of the tab.
    Tab(u64),
}

pub enum View {
    /// A tab from the last session that was not looked at yet.
    Waiting,
    Loading,
    Editor(Box<Editor>),
    Grid(Box<Grid>),
    Doc(Box<DocView>),
    Diff(Box<DiffView>),
    Message(String),
}

pub struct Tab {
    pub id: u64,
    pub path: Option<PathBuf>,
    pub title: String,
    pub view: View,
    /// The version of the file that was read or written last.
    disk: Option<Stamp>,
    /// The tab compares two versions of its file.
    is_diff: bool,
    /// Where to go once the file is loaded.
    go_to: Option<(usize, Spot)>,
    /// The committed version is being read.
    base_running: bool,
    /// Cancels the load that runs now.
    load: Arc<AtomicBool>,
    /// The committed version has to be read (again); `base_job` numbers these reads.
    base_wanted: bool,
    base_job: u64,
    /// The version of the text whose changed lines are being computed.
    hunks_running: Option<u64>,
    as_text: bool,
}

impl Tab {
    pub fn is_dirty(&self) -> bool {
        match &self.view {
            View::Editor(e) => e.buffer.is_dirty(),
            View::Grid(g) => g.is_dirty(),
            _ => false,
        }
    }

    /// Shows the newest version of its file, because nothing here would be lost.
    fn follows_disk(&self) -> bool {
        let is_busy = matches!(&self.view, View::Grid(g) if g.is_saving());

        !self.is_diff && !is_busy && !matches!(self.view, View::Waiting | View::Loading) && !self.is_dirty()
    }

    /// Goes to the place that was asked for before the file was loaded.
    fn arrive(&mut self) {
        match &mut self.view {
            View::Editor(editor) => {
                if let Some((line, spot)) = self.go_to.take() {
                    editor.go_to(line, spot);
                }
            }
            View::Grid(grid) => {
                if let Some((line, spot)) = self.go_to.take() {
                    grid.go_to(line, spot);
                }
            }
            _ => {}
        }
    }

    fn scroll(&mut self) -> Option<&mut Scroll> {
        match &mut self.view {
            View::Editor(e) => Some(&mut e.scroll),
            View::Grid(g) => Some(&mut g.scroll),
            View::Doc(d) => Some(&mut d.scroll),
            View::Diff(d) => Some(&mut d.scroll),
            _ => None,
        }
    }
}

pub enum Loaded {
    Text(Box<Buffer>, Lang),
    Rows(Arc<RowFile>),
    Workbook(Arc<Workbook>),
    Doc(Box<Document>),
}

/// Results of background work. Those with a flag are dropped when the flag was set meanwhile.
pub enum Msg {
    Loaded(u64, Arc<AtomicBool>, Result<(Loaded, Option<Stamp>)>),
    Saved(u64, PathBuf, io::Result<Option<RowFile>>),
    Files(PathBuf, Vec<String>),
    Found(u64, FileMatches),
    SearchDone(u64, Option<String>),
    Status(PathBuf, Option<RepoStatus>),
    /// The tab and the number of the job.
    Base(u64, u64, Option<Arc<str>>),
    /// The same, and the version of the text.
    Hunks(u64, u64, u64, Vec<Hunk>),
    Definitions(Arc<AtomicBool>, String, Vec<Location>),
    Sheet(u64, Arc<AtomicBool>, SheetEvent),
    SheetDone(u64, Arc<AtomicBool>, Option<String>),
    /// More rows were found.
    Rows,
    GridFound(u64, Arc<AtomicBool>, io::Result<Option<CellPos>>),
    Diff(u64, Result<Box<DiffView>, String>),
    Tree(PathBuf, u64, Vec<TreeRow>),
    Stamps(HashMap<PathBuf, Stamp>),
    Replaced(tree::Replaced),
    Deleted(PathBuf, Result<()>),
    /// The flag tells that the user asked for it.
    Latest(bool, Result<Release>),
    Installed(Release, Result<PathBuf>),
    Open(Vec<PathBuf>),
}

/// Sends messages to the window from any thread.
#[derive(Clone)]
pub struct Proxy {
    sender: Sender<Msg>,
    window: Window,
}

impl Proxy {
    /// False when the window is gone.
    pub fn send(&self, msg: Msg) -> bool {
        let sent = self.sender.send(msg).is_ok();
        self.window.wake();

        sent
    }
}

pub struct App {
    pub ui: Ui,
    pub window: Window,
    pub settings: Settings,
    pub proxy: Proxy,
    inbox: Receiver<Msg>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    next_id: u64,
    closed: Vec<PathBuf>,
    pub root: Option<PathBuf>,
    pub sidebar: Sidebar,
    pub palette: Option<Palette>,
    pub modal: Option<Modal>,
    pub menu: Option<Menu>,
    /// Questions that came up while another one was open.
    waiting: VecDeque<Modal>,
    /// The tab that is shown, by its id.
    shown: Option<u64>,
    /// What the open question wants to delete, as it was when the question came up.
    deleting: Option<(PathBuf, Identity)>,
    /// The replacement that the open question is about.
    plan: Option<Plan>,
    /// What is being deleted now.
    removing: Option<PathBuf>,
    /// Background work that changes files holds a copy.
    changing: Arc<()>,
    pub find: Option<FindBar>,
    pub focus: Focus,
    files: Arc<Vec<String>>,
    files_cancel: Arc<AtomicBool>,
    pub status: Option<RepoStatus>,
    status_running: bool,
    status_again: bool,
    definition_cancel: Arc<AtomicBool>,
    find_cancel: Arc<AtomicBool>,
    back: Vec<(PathBuf, usize, usize)>,
    forward: Vec<(PathBuf, usize, usize)>,
    drag: Option<Drag>,
    /// The rect of the hovered thing, to redraw only when it changes.
    hovered: Option<Rect>,
    /// The mouse rests on something, so its tip shows.
    tip_on: bool,
    pub toast: Option<(String, Instant)>,
    /// The new version that waits for a yes.
    release: Option<Release>,
    installing: bool,
    /// The new program, when an update is in place.
    pub restart: Option<PathBuf>,
    /// The window closes only to start the new version.
    pub restarts: bool,
    quitting: bool,
    /// Tabs that close as soon as they are saved.
    closing: Vec<u64>,
    /// A search in a sheet that waits until the sheet is loaded: the tab and the direction.
    find_later: Option<(u64, bool)>,
    /// Set when everything is saved or given up; the window then closes.
    pub quit: bool,
    pub maximized: bool,
    pub tab_scroll: i32,
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// How many background jobs run now, and how many were started so far.
static WORKING: AtomicUsize = AtomicUsize::new(0);
static STARTED: AtomicUsize = AtomicUsize::new(0);

#[cfg(feature = "script")]
pub fn is_working() -> bool {
    WORKING.load(Ordering::Acquire) > 0
}

#[cfg(feature = "script")]
pub fn started_jobs() -> usize {
    STARTED.load(Ordering::Acquire)
}

/// Counts a job as done, also when it crashed.
struct Job;

impl Drop for Job {
    fn drop(&mut self) {
        WORKING.fetch_sub(1, Ordering::Release);
    }
}

fn spawn<F: FnOnce() + Send + 'static>(name: &str, work: F) {
    fn run<F: FnOnce()>(work: &Mutex<Option<F>>) {
        let work = work.lock().unwrap().take();

        if let Some(work) = work {
            let _job = Job;
            work();
        }
    }

    WORKING.fetch_add(1, Ordering::Relaxed);
    STARTED.fetch_add(1, Ordering::Relaxed);
    let work = Arc::new(Mutex::new(Some(work)));
    let copy = work.clone();
    // Word and HTML files may nest deeply, so the stack is larger than the default.
    let thread = std::thread::Builder::new()
        .name(name.to_owned())
        .stack_size(8 << 20)
        .spawn(move || run(&copy));

    // Without a new thread the window has to wait, but the result still arrives.
    if thread.is_err() {
        run(&work);
    }
}

const EXCEL: [&str; 4] = ["xlsx", "xlsm", "xltx", "xls"];
const WORD: [&str; 4] = ["docx", "docm", "dotx", "doc"];

/// A text file, or None in the place of the text when it is not one or it is too large.
fn read_text(path: &Path) -> io::Result<(Option<Stamp>, Option<Vec<u8>>)> {
    let file = File::open(path)?;
    // From before the read: a change in the middle of it is then noticed later.
    let stamp = Stamp::from_metadata(&file.metadata()?);

    Ok((stamp, files::read_limited(file, MAX_EDITABLE)?))
}

/// Reads a file in the way that fits its type. Runs on any thread.
fn load(path: &Path, as_text: bool) -> Result<(Loaded, Option<Stamp>)> {
    let kind = extension(path);
    let stamp = Stamp::of(path);
    let mut head = Vec::new();
    File::open(path)?.take(8192).read_to_end(&mut head)?;
    let is_utf16 = head.starts_with(b"\xFF\xFE") || head.starts_with(b"\xFE\xFF");
    let rows = |format| {
        let rows = RowFile::open(path, format)?;
        let stamp = rows.stamp();

        Ok((Loaded::Rows(Arc::new(rows)), stamp))
    };

    if !as_text {
        match kind.as_str() {
            // The table view cannot read UTF-16, but the editor can.
            "csv" if !is_utf16 => return rows(None),
            "tsv" if !is_utf16 => return rows(Some(Format::Csv { delimiter: b'\t' })),
            k if EXCEL.contains(&k) => {
                return Ok((Loaded::Workbook(Arc::new(Workbook::open(path)?)), stamp));
            }
            k if WORD.contains(&k) => return Ok((Loaded::Doc(Box::new(word::open(path)?)), stamp)),
            _ => {}
        }
    }

    const NO_TEXT: &str = "This is not a text file, so Kilat cannot show it.";
    let (stamp, bytes) = read_text(path)?;
    let Some(bytes) = bytes else {
        if is_utf16 {
            bail!("This file uses UTF-16. Kilat opens such files up to 128 MB.");
        }

        if head.contains(&0) {
            bail!(NO_TEXT);
        }

        return rows(Some(Format::Lines));
    };
    let (buffer, lang) = Buffer::from_bytes(&bytes, path).context(NO_TEXT)?;

    Ok((Loaded::Text(Box::new(buffer), lang), stamp))
}

/// Compares a file with its committed version. `old` is the name of that version when it is another
/// one, and `open` the text in the editor. The error is a text for the user.
fn compare(path: &Path, old: Option<String>, open: Option<Rope>) -> Result<DiffView, String> {
    const TOO_LARGE: &str = "This file is too large to compare.";
    let decode = |bytes: Vec<u8>| kilat_core::buffer::decode(&bytes).map(|d| d.0);
    let root = git::find_root(path).ok_or("This file is not in a git repository.")?;
    let relative = old
        .or_else(|| git::relative(&root, path))
        .ok_or("Git cannot use the name of this file.")?;
    let before = match git::head_file(&root, &relative) {
        Some(HeadFile::Content(bytes)) => decode(bytes),
        Some(HeadFile::Missing) => Some(String::new()),
        Some(HeadFile::TooLarge) => return Err(TOO_LARGE.to_owned()),
        None => return Err("Git could not read the committed version of this file.".to_owned()),
    };
    let after = match open {
        Some(text) if text.byte_len() as u64 > MAX_COMPARED => return Err(TOO_LARGE.to_owned()),
        Some(text) => Some(text.to_string()),
        None => match File::open(path).and_then(|f| files::read_limited(f, MAX_COMPARED)) {
            Ok(Some(bytes)) => decode(bytes),
            Ok(None) => return Err(TOO_LARGE.to_owned()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Some(String::new()),
            Err(error) => return Err(format!("The file could not be read: {error}")),
        },
    };

    if [&before, &after]
        .into_iter()
        .flatten()
        .any(|text| !git::is_comparable(text))
    {
        return Err(TOO_LARGE.to_owned());
    }

    Ok(DiffView::new(path, before, after))
}

impl App {
    pub fn new(window: Window, settings: Settings, scale: f32) -> Result<Self> {
        let (sender, inbox) = channel();
        let mut text = TextEngine::new()?;
        text.mono_family = settings.font.clone();
        let theme = if settings.is_dark() { &DARK } else { &LIGHT };
        let ui = Ui {
            canvas: Canvas::default(),
            text,
            theme,
            scale,
            code_size: settings.font_size,
            hits: Vec::new(),
            mouse: (-1, -1),
            hover: true,
            caret_on: true,
            focused: true,
            caret_rect: Rect::default(),
            tip: None,
            animating: false,
            now: Instant::now(),
        };
        window.set_dark(theme.dark);

        Ok(Self {
            ui,
            window,
            sidebar: Sidebar::new(settings.sidebar_width),
            settings,
            proxy: Proxy { sender, window },
            inbox,
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            closed: Vec::new(),
            root: None,
            palette: None,
            modal: None,
            menu: None,
            waiting: VecDeque::new(),
            shown: None,
            deleting: None,
            plan: None,
            removing: None,
            changing: Arc::default(),
            find: None,
            focus: Focus::View,
            files: Arc::default(),
            files_cancel: Arc::default(),
            status: None,
            status_running: false,
            status_again: false,
            definition_cancel: Arc::default(),
            find_cancel: Arc::default(),
            back: Vec::new(),
            forward: Vec::new(),
            drag: None,
            hovered: None,
            tip_on: false,
            toast: None,
            release: None,
            installing: false,
            restart: None,
            restarts: false,
            quitting: false,
            closing: Vec::new(),
            find_later: None,
            quit: false,
            maximized: false,
            tab_scroll: 0,
        })
    }

    // ---- Tabs and files

    pub fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    fn tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    fn tab_by_id(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn editor(&mut self) -> Option<&mut Editor> {
        match self.tabs.get_mut(self.active).map(|t| &mut t.view) {
            Some(View::Editor(editor)) => Some(editor),
            _ => None,
        }
    }

    fn new_tab(&mut self, path: Option<PathBuf>, title: String, view: View) -> Tab {
        let id = self.next_id;
        self.next_id += 1;

        Tab {
            id,
            path,
            title,
            view,
            disk: None,
            is_diff: false,
            go_to: None,
            load: Arc::default(),
            base_wanted: true,
            base_job: 0,
            base_running: false,
            hunks_running: None,
            as_text: false,
        }
    }

    /// Adds a tab behind the active one and shows it.
    fn add_tab(&mut self, tab: Tab) {
        let at = (self.active + 1).min(self.tabs.len());
        self.tabs.insert(at, tab);
        self.select_tab(at);
    }

    /// Adds a tab that loads its file when the user looks at it.
    pub fn add_waiting_tab(&mut self, path: PathBuf) {
        let title = file_title(&path);
        let tab = self.new_tab(Some(path), title, View::Waiting);
        self.tabs.push(tab);
    }

    pub fn select_tab(&mut self, index: usize) {
        self.active = index.min(self.tabs.len().saturating_sub(1));
        self.focus = Focus::View;
        let shown = self.tab().map(|t| t.id);

        // A list or a menu is about the tab that it was opened for.
        if self.shown != shown {
            self.shown = shown;
            self.menu = None;
            self.palette = None;
        }

        // The answer to a question from another tab would be a surprise here.
        self.definition_cancel.store(true, Ordering::Relaxed);

        if let Some(tab) = self.tabs.get(self.active)
            && matches!(tab.view, View::Waiting)
        {
            self.load_tab(self.active);
        }

        let title = self.tab().map(|t| t.title.clone());
        self.window.set_title(title.as_deref());
        self.sidebar.follow(
            self.tabs.get(self.active).and_then(|t| t.path.as_deref()),
            self.root.as_deref(),
        );
        self.redraw();
    }

    /// Opens a path from the command line, which may end with a line and a column.
    pub fn open_argument(&mut self, path: &Path) {
        if !path.exists()
            && let Some((name, Some((line, column)))) = path.to_str().map(search::split_place)
            && Path::new(name).is_file()
        {
            self.open(Path::new(name), Some((line - 1, Spot::Column(column - 1))));
            return;
        }

        self.open(path, None);
    }

    /// Opens a file, or shows its tab when it is already open.
    pub fn open(&mut self, path: &Path, go_to: Option<(usize, Spot)>) {
        // One file has one path, so that paths can be compared.
        let path = &files::real_case(path);

        if path.is_dir() {
            self.open_folder(path);
            return;
        }

        if let Some(index) = self
            .tabs
            .iter()
            .position(|t| t.path.as_deref() == Some(path) && !t.is_diff)
        {
            self.tabs[index].go_to = go_to;
            self.select_tab(index);
            self.tabs[index].arrive();
            return;
        }

        let mut tab = self.new_tab(Some(path.to_owned()), file_title(path), View::Loading);
        tab.go_to = go_to;

        // An untouched empty tab makes place for the file.
        if self.tab().is_some_and(|t| {
            t.path.is_none()
                && matches!(&t.view, View::Editor(e) if e.buffer.is_empty() && !e.buffer.is_dirty())
        }) {
            self.tabs[self.active] = tab;
            self.select_tab(self.active);
        } else {
            self.add_tab(tab);
        }

        self.load_tab(self.active);
    }

    /// Reads the file of a tab that shows nothing worth keeping.
    fn load_tab(&mut self, index: usize) {
        let tab = &mut self.tabs[index];

        if let View::Grid(grid) = &tab.view {
            grid.cancel();
        }

        tab.view = View::Loading;
        self.start_load(index);
    }

    /// Reads the file of a tab. What the tab shows stays until the file is there.
    fn start_load(&mut self, index: usize) {
        let tab = &mut self.tabs[index];
        let Some(path) = tab.path.clone() else {
            return;
        };

        let (id, as_text) = (tab.id, tab.as_text);
        tab.load.store(true, Ordering::Relaxed);
        tab.load = Arc::default();
        let kind = extension(&path);
        let office = !as_text && [EXCEL, WORD].concat().contains(&kind.as_str());
        let is_small = Stamp::of(&path).is_none_or(|s| s.size <= LOAD_NOW);
        // While a new version loads in the background, the user could change the old one.
        let is_editable = matches!(tab.view, View::Editor(_) | View::Grid(_));

        if !office && (is_small || is_editable) {
            let result = load(&path, as_text);
            self.loaded(id, result);
            return;
        }

        let (proxy, cancel) = (self.proxy.clone(), tab.load.clone());
        spawn("load", move || {
            let result = load(&path, as_text);
            proxy.send(Msg::Loaded(id, cancel, result));
        });
    }

    fn loaded(&mut self, id: u64, result: Result<(Loaded, Option<Stamp>)>) {
        let (wrap_all, tab_width) = (self.settings.wrap, self.settings.tab_width);
        let proxy = self.proxy.clone();
        let Some(tab) = self.tab_by_id(id) else {
            return;
        };

        let result = result.map(|(loaded, stamp)| {
            tab.disk = stamp;
            loaded
        });
        let old = match &tab.view {
            View::Grid(grid) if result.is_ok() => {
                grid.cancel();
                Some((grid.place(), grid.sheet()))
            }
            _ => None,
        };

        match result {
            Ok(Loaded::Text(buffer, lang)) => {
                let wrap = wrap_all || matches!(lang, Lang::Markdown | Lang::Plain);
                let mut editor = Editor::new(*buffer, lang, wrap);
                editor.buffer.tab_width = tab_width;
                tab.view = View::Editor(Box::new(editor));
                tab.base_wanted = true;
            }
            Ok(Loaded::Rows(rows)) => {
                let mut grid = Grid::rows(rows.clone());

                if let Some((place, _)) = old {
                    grid.restore_place(place);
                }

                tab.view = View::Grid(Box::new(grid));
                spawn("scan", move || {
                    rows.scan(|| {
                        proxy.send(Msg::Rows);
                    });
                });
            }
            Ok(Loaded::Workbook(book)) => {
                let sheets = book.sheets().len();
                let grid = Grid::workbook(book);
                let sheet = old.map(|o| o.1).filter(|s| *s < sheets).unwrap_or(grid.sheet());
                tab.view = View::Grid(Box::new(grid));
                self.load_sheet(id, sheet);
            }
            Ok(Loaded::Doc(doc)) => {
                let warning = doc.warning.clone();
                tab.view = View::Doc(Box::new(DocView::new(*doc)));

                if let Some(warning) = warning {
                    self.say(&warning);
                }
            }
            Err(error) if matches!(tab.view, View::Loading | View::Message(_)) => {
                tab.view = View::Message(format!("{error:#}"));
            }
            // The old version is still there, and the next check tries it again.
            Err(error) => {
                let text = format!("{} changed, but it cannot be shown: {error:#}", tab.title);
                self.say(&text);
            }
        }

        if let Some(tab) = self.tab_by_id(id) {
            tab.arrive();
        }

        self.redraw();
    }

    fn load_sheet(&mut self, id: u64, sheet: usize) {
        let proxy = self.proxy.clone();
        let Some(Tab {
            view: View::Grid(grid),
            ..
        }) = self.tab_by_id(id)
        else {
            return;
        };

        let Some((book, cancel)) = grid.start_sheet(sheet) else {
            return;
        };

        // A search in the old sheet has nothing to say about the new one.
        self.cancel_find();

        spawn("sheet", move || {
            let result = book.load_sheet(sheet, &mut |event| {
                proxy.send(Msg::Sheet(id, cancel.clone(), event));
                !cancel.load(Ordering::Relaxed)
            });
            let warning = match result {
                Err(error) => Some(format!("Part of this sheet could not be read: {error:#}")),
                Ok(_) => book.warning().map(str::to_owned),
            };
            proxy.send(Msg::SheetDone(id, cancel, warning));
        });
    }

    /// The name of a file in the last commit, when git knows that it was renamed.
    fn old_name(&self, path: &Path) -> Option<String> {
        let changes = &self.status.as_ref()?.changes;

        changes.iter().find(|c| c.path == path).map(|c| c.old.clone())
    }

    /// Reads the committed version of the active file, for the marks of changed lines.
    fn load_base(&mut self) {
        let proxy = self.proxy.clone();
        let Some(path) = self.tab().and_then(|t| t.path.clone()) else {
            return;
        };

        let old = self.old_name(&path);
        let tab = &mut self.tabs[self.active];
        tab.base_wanted = false;
        tab.base_running = true;
        tab.base_job += 1;
        let (id, job) = (tab.id, tab.base_job);

        spawn("base", move || {
            let base = (|| {
                let root = git::find_root(&path)?;
                let relative = old.or_else(|| git::relative(&root, &path))?;
                let HeadFile::Content(bytes) = git::head_file(&root, &relative)? else {
                    return None;
                };

                let (text, _, _) = kilat_core::buffer::decode(&bytes)?;

                git::is_comparable(&text).then(|| Arc::from(text))
            })();
            proxy.send(Msg::Base(id, job, base));
        });
    }

    /// Compares the active text with the committed one again when one of them changed.
    fn update_hunks(&mut self) {
        let proxy = self.proxy.clone();

        if self
            .tab()
            .is_some_and(|t| t.base_wanted && matches!(t.view, View::Editor(_)))
        {
            self.load_base();
        }

        let Some(tab) = self.tab_mut() else {
            return;
        };

        let View::Editor(editor) = &tab.view else {
            return;
        };

        let version = editor.buffer.version();
        let Some(base) = editor
            .base
            .clone()
            .filter(|_| editor.hunks_version != Some(version))
        else {
            return;
        };

        // The changes always belong to the newest committed version.
        if tab.base_running || tab.hunks_running.is_some() {
            return;
        }

        tab.hunks_running = Some(version);
        let (id, job, rope) = (tab.id, tab.base_job, editor.buffer.rope().clone());
        spawn("hunks", move || {
            let is_small = rope.byte_len() as u64 <= MAX_COMPARED;
            let text = is_small
                .then(|| rope.to_string())
                .filter(|t| git::is_comparable(t));
            let hunks = text.map_or_else(Vec::new, |text| git::diff(&base, &text));
            proxy.send(Msg::Hunks(id, job, version, hunks));
        });
    }

    pub fn close_tab(&mut self, index: usize) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };

        if matches!(&tab.view, View::Grid(g) if g.is_saving()) {
            let id = tab.id;
            self.close_when_saved(id);
            return;
        }

        if tab.is_dirty() {
            let (id, title) = (tab.id, tab.title.clone());
            self.select_tab(index);
            self.ask(
                &format!("Save the changes to {title}?"),
                "They are lost if you don't save them.",
                vec![
                    ("Save", ModalAction::SaveAndClose(id)),
                    ("Don't save", ModalAction::DiscardAndClose(id)),
                    ("Cancel", ModalAction::Cancel),
                ],
            );
            return;
        }

        self.remove_tab(index);
    }

    fn remove_tab(&mut self, index: usize) {
        self.take_out(index);
        let next = if index < self.active {
            self.active - 1
        } else {
            self.active
        };
        self.select_tab(next);
    }

    /// Closes many tabs, but not those with something to save.
    fn close_tabs(&mut self, which: impl Fn(&Tab) -> bool) {
        let active = self.tab().map(|t| t.id);
        let mut stay = false;

        for index in (0..self.tabs.len()).rev() {
            let tab = &self.tabs[index];

            if !which(tab) {
                continue;
            }

            if tab.is_dirty() || matches!(&tab.view, View::Grid(g) if g.is_saving()) {
                stay = true;
            } else {
                self.take_out(index);
            }
        }

        let index = self.tabs.iter().position(|t| Some(t.id) == active);
        self.select_tab(index.unwrap_or(self.active));

        if stay {
            self.say("Files with unsaved changes stay open.");
        }
    }

    fn take_out(&mut self, index: usize) {
        let tab = self.tabs.remove(index);
        tab.load.store(true, Ordering::Relaxed);

        self.closing.retain(|id| *id != tab.id);

        if let View::Grid(grid) = &tab.view {
            grid.cancel();
        }

        if let Some(path) = tab.path.filter(|_| !tab.is_diff) {
            self.closed.push(path);
        }

        if self.tabs.is_empty() {
            self.find = None;
        }
    }

    fn ask(&mut self, title: &str, text: &str, buttons: Vec<(&'static str, ModalAction)>) {
        self.ask_with(title, text, buttons, 0);
    }

    /// Asks something that the user does not expect now. Return takes the last button, which changes
    /// nothing, because the user may be typing.
    fn ask_later(&mut self, title: &str, text: &str, buttons: Vec<(&'static str, ModalAction)>) {
        let last = buttons.len() - 1;
        self.ask_with(title, text, buttons, last);
    }

    fn ask_with(
        &mut self,
        title: &str,
        text: &str,
        buttons: Vec<(&'static str, ModalAction)>,
        default: usize,
    ) {
        let modal = Modal {
            title: title.to_owned(),
            text: text.to_owned(),
            buttons,
            default,
        };

        if self.modal.is_some() {
            self.waiting.push_back(modal);
        } else {
            self.modal = Some(modal);
        }

        self.redraw();
    }

    /// Whether files are being replaced or deleted in the background.
    fn is_changing(&self) -> bool {
        Arc::strong_count(&self.changing) > 1
    }

    fn show_error(&mut self, title: &str, error: &str) {
        self.ask(title, error, vec![("OK", ModalAction::Dismiss)]);
    }

    fn close_when_saved(&mut self, id: u64) {
        if !self.closing.contains(&id) {
            self.closing.push(id);
        }
    }

    /// Keeps the tab and the window open, because something was not saved.
    fn stay_open(&mut self) {
        self.closing.clear();
        self.quitting = false;
        self.restarts = false;
    }

    /// Saves a tab, or asks first when something would be lost. Ends in `saved`.
    fn save_tab(&mut self, index: usize, request: SaveRequest) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };

        let id = tab.id;
        match &tab.view {
            View::Editor(editor) if !request.to_utf8 && !editor.buffer.fits_encoding() => {
                let encoding = editor.buffer.encoding.name();
                self.ask(
                    "Save this file as UTF-8?",
                    &format!("Its encoding, {encoding}, has no code for some of the characters."),
                    vec![
                        (
                            "Save as UTF-8",
                            ModalAction::Save(
                                id,
                                SaveRequest {
                                    to_utf8: true,
                                    ..request
                                },
                            ),
                        ),
                        ("Cancel", ModalAction::Cancel),
                    ],
                );
                return;
            }
            View::Editor(_) => {}
            View::Grid(grid) if grid.is_saving() => return,
            View::Grid(grid) if grid.is_editable() => {}
            _ => {
                self.say("This file is read-only in Kilat.");
                self.stay_open();
                return;
            }
        }

        let old = tab.path.clone();
        let path = match &old {
            Some(path) if !request.ask_name => path.clone(),
            _ => {
                let folder = old
                    .as_deref()
                    .and_then(Path::parent)
                    .or(self.root.as_deref())
                    .map(Path::to_owned);
                let name = tab.title.clone();
                let Some(path) = self.window.save_dialog(folder.as_deref(), &name) else {
                    self.stay_open();
                    return;
                };

                path
            }
        };

        if let Err(error) = self.check_place(&path, Some(id)) {
            self.stay_open();
            self.show_error("The file was not saved", &error.to_string());
            return;
        }

        let now = Stamp::of(&path);
        let known = request.overwrite.or(self.tabs[index].disk);

        if old.as_ref() == Some(&path) && now.is_some() && now != known {
            self.ask_overwrite(id, request.to_utf8);
            return;
        }

        // Checked again right before the file is replaced.
        let expect = Expect::Version(now);

        match &mut self.tabs[index].view {
            View::Editor(editor) => {
                let result = editor.buffer.save(&path, expect, request.to_utf8);
                self.saved(id, path, request.to_utf8, result);
            }
            View::Grid(grid) => {
                let Some(rows) = grid.start_save() else {
                    self.stay_open();
                    self.show_notice();
                    return;
                };

                let proxy = self.proxy.clone();
                spawn("save", move || {
                    let result = rows.save(&path, expect);
                    proxy.send(Msg::Saved(id, path, result));
                });
            }
            _ => {}
        }
    }

    fn ask_overwrite(&mut self, id: u64, to_utf8: bool) {
        let Some(path) = self.tab_by_id(id).and_then(|t| t.path.clone()) else {
            return;
        };

        // The answer counts only for the version that is there now.
        let request = SaveRequest {
            ask_name: false,
            to_utf8,
            overwrite: Stamp::of(&path),
        };
        let reload = ("Load the new version", ModalAction::Reload(id));
        let cancel = ("Cancel", ModalAction::Cancel);
        let title = "The file changed on the disk";

        if self.grid_by_id(id).is_some_and(|g| !g.is_intact()) {
            self.ask(
                title,
                "Another program wrote into it, so Kilat cannot save your changes there. \
                 Copy the changed cells before you load the new version.",
                vec![("Keep editing", ModalAction::Cancel), reload],
            );
            return;
        }

        self.ask(
            title,
            "Another program changed it after you opened it here.",
            vec![("Overwrite", ModalAction::Save(id, request)), reload, cancel],
        );
    }

    /// A table was saved in the background.
    fn rows_saved(&mut self, id: u64, path: PathBuf, result: io::Result<Option<RowFile>>) {
        let Some(index) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };

        let View::Grid(grid) = &mut self.tabs[index].view else {
            return;
        };

        match result {
            Ok(Some(rows)) => {
                let stamp = rows.stamp();
                grid.saved(Some(rows));
                self.saved(id, path, false, Ok(stamp));
            }
            // It was saved, and another program changed it again already.
            Ok(None) => {
                grid.saved(None);
                self.saved(id, path, false, Ok(None));

                if let Some(index) = self.tabs.iter().position(|t| t.id == id) {
                    self.start_load(index);
                }
            }
            Err(error) => {
                grid.saved(None);
                self.saved(id, path, false, Err(error));
            }
        }
    }

    fn saved(&mut self, id: u64, path: PathBuf, to_utf8: bool, result: io::Result<Option<Stamp>>) {
        let Some(index) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };

        let same_file = self.tabs[index].path.as_ref() == Some(&path);

        match result {
            Ok(stamp) => {
                let lang = Lang::detect(&path, &self.first_line(index));
                let is_settings = path == files::real_case(&crate::settings::path());
                let tab = &mut self.tabs[index];
                tab.disk = stamp;
                tab.title = file_title(&path);
                tab.path = Some(path);

                if let View::Editor(editor) = &mut tab.view
                    && !same_file
                {
                    editor.set_lang(lang);
                    editor.base = None;
                    editor.hunks.clear();
                    tab.base_wanted = true;
                }

                if index == self.active {
                    self.window.set_title(Some(&self.tabs[index].title));
                }

                if is_settings {
                    self.reload_settings();
                }

                self.disk_changed();

                if self.closing.contains(&id) {
                    self.remove_tab(index);
                }

                if self.quitting && self.modal.is_none() {
                    self.try_quit();
                }
            }
            Err(error) if same_file && files::is_conflict(&error) => self.ask_overwrite(id, to_utf8),
            Err(error) => {
                self.stay_open();
                self.show_error("The file was not saved", &error.to_string());
            }
        }

        self.redraw();
    }

    fn first_line(&self, index: usize) -> String {
        let mut line = String::new();

        if let View::Editor(editor) = &self.tabs[index].view {
            editor.buffer.read_line(0, &mut line);
        }

        line
    }

    /// Reads a file again after another program changed it. Undo brings the old text back.
    fn reload(&mut self, index: usize) {
        let Some(path) = self.tabs[index].path.clone() else {
            return;
        };

        let tab = &mut self.tabs[index];
        let View::Editor(editor) = &mut tab.view else {
            self.start_load(index);
            return;
        };

        match read_text(&path) {
            Ok((stamp, bytes)) => {
                let Some((text, encoding, bom)) = bytes.and_then(|b| kilat_core::buffer::decode(&b)) else {
                    // It is another kind of file now.
                    self.start_load(index);
                    return;
                };

                editor.buffer.reload(&text, encoding, bom);
                tab.disk = stamp;
                tab.base_wanted = true;
            }
            // The text stays, and the next check tries it again.
            Err(error) => {
                let text = format!("{} changed, but it could not be read: {error}", tab.title);
                self.say(&text);
            }
        }
    }

    pub fn open_folder(&mut self, path: &Path) {
        if !path.is_dir() {
            self.settings.recent.retain(|f| f != path);
            self.say("This folder does not exist any more.");
            return;
        }

        let path = &files::real_case(path);
        self.root = Some(path.to_owned());
        self.settings.remember_folder(path);
        self.sidebar.set_status(None);
        self.files = Arc::default();
        self.status = None;
        self.definition_cancel.store(true, Ordering::Relaxed);
        self.ui.hits.clear();
        self.sidebar.open_root(path);
        self.settings.sidebar = true;
        self.refresh_status();
        self.redraw();
    }

    fn refresh_status(&mut self) {
        let Some(folder) = self.root.clone() else {
            return;
        };

        if self.status_running {
            self.status_again = true;
            return;
        }

        self.status_running = true;
        let proxy = self.proxy.clone();
        spawn("status", move || {
            let status = git::find_root(&folder).and_then(|root| git::status(&root));
            proxy.send(Msg::Status(folder, status));
        });
    }

    // ---- Messages

    /// Handles what the background work sent. False when there was nothing.
    pub fn receive(&mut self) -> bool {
        let mut any = false;

        while let Ok(msg) = self.inbox.try_recv() {
            self.handle(msg);
            any = true;
        }

        any
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Loaded(id, cancel, result) => {
                if !cancel.load(Ordering::Relaxed) {
                    self.loaded(id, result);
                }
            }
            Msg::Saved(id, path, result) => self.rows_saved(id, path, result),
            Msg::Files(root, files) => {
                if self.root.as_ref() == Some(&root) {
                    self.files = Arc::new(files);

                    if let Some(palette) = self.palette.as_mut().filter(|p| p.kind == PaletteKind::Files) {
                        palette.set_files(self.files.clone());
                    }
                }
            }
            Msg::Found(job, matches) => {
                self.sidebar.add_found(job, matches);
                self.ui.hits.clear();
            }
            Msg::SearchDone(job, error) => {
                self.sidebar.search_done(job, error);
                // The rows moved, so a click means nothing before they are drawn again.
                self.ui.hits.clear();
            }
            Msg::Status(folder, status) => {
                self.status_running = false;

                if self.root.as_ref() == Some(&folder) {
                    self.sidebar.set_status(status.as_ref());
                    self.status = status;
                    self.look_for_renames();
                }

                if std::mem::take(&mut self.status_again) {
                    self.refresh_status();
                }
            }
            Msg::Base(id, job, base) => {
                if let Some(tab) = self.tab_by_id(id).filter(|t| t.base_job == job) {
                    tab.base_running = false;

                    if let View::Editor(editor) = &mut tab.view
                        && editor.base != base
                    {
                        editor.base = base;
                        editor.hunks_version = None;
                        editor.hunks.clear();
                    }
                }
            }
            Msg::Hunks(id, job, version, hunks) => {
                if let Some(tab) = self.tab_by_id(id) {
                    tab.hunks_running = None;

                    if tab.base_job == job
                        && let View::Editor(editor) = &mut tab.view
                    {
                        editor.hunks = hunks;
                        editor.hunks_version = Some(version);
                    }
                }
            }
            Msg::Definitions(cancel, name, places) => {
                if !cancel.load(Ordering::Relaxed) {
                    self.show_definitions(&name, places);
                }
            }
            Msg::Sheet(id, cancel, event) => {
                if !cancel.load(Ordering::Relaxed)
                    && let Some(grid) = self.grid_by_id(id)
                {
                    grid.add(event);
                }
            }
            Msg::SheetDone(id, cancel, warning) => {
                if !cancel.load(Ordering::Relaxed) {
                    if let Some(grid) = self.grid_by_id(id) {
                        grid.sheet_done();
                    }

                    if let Some(warning) = warning {
                        self.say(&warning);
                    }

                    if let Some((_, forward)) = self.find_later.take_if(|f| f.0 == id)
                        && self.tab().is_some_and(|t| t.id == id)
                    {
                        self.find_next(forward, false);
                    }
                }
            }
            Msg::Rows => {}
            Msg::GridFound(id, cancel, place) => {
                if !cancel.load(Ordering::Relaxed)
                    && let Some(grid) = self.grid_by_id(id)
                {
                    match place {
                        Ok(Some(place)) => grid.select(place.row, place.column),
                        Ok(None) => self.say("Nothing found."),
                        Err(error) => self.say(&format!("The search stopped: {error}")),
                    }
                }
            }
            Msg::Diff(id, result) => {
                if let Some(tab) = self.tab_by_id(id) {
                    tab.view = match result {
                        Ok(view) => View::Diff(view),
                        Err(text) => View::Message(text),
                    };
                }
            }
            Msg::Tree(root, job, rows) => self.tree_read(&root, job, rows),
            Msg::Stamps(stamps) => self.compare_stamps(&stamps),
            Msg::Replaced(done) => self.replaced(done),
            Msg::Deleted(path, result) => self.deleted(&path, result),
            Msg::Latest(by_user, result) => self.latest_known(by_user, result),
            Msg::Installed(release, result) => self.installed(release, result),
            Msg::Open(paths) => {
                for path in paths {
                    self.open_argument(&path);
                }

                self.window.bring_to_front();
            }
        }

        self.redraw();
    }

    fn grid_by_id(&mut self, id: u64) -> Option<&mut Grid> {
        match self.tab_by_id(id).map(|t| &mut t.view) {
            Some(View::Grid(grid)) => Some(grid),
            _ => None,
        }
    }

    /// A renamed file has its committed version under the old name.
    fn look_for_renames(&mut self) {
        let Some(status) = &self.status else {
            return;
        };

        for change in status.changes.iter().filter(|c| c.status == Status::Renamed) {
            for tab in self
                .tabs
                .iter_mut()
                .filter(|t| t.path.as_ref() == Some(&change.path))
            {
                tab.base_wanted |= matches!(&tab.view, View::Editor(e) if e.base.is_none());
            }
        }
    }

    /// Shows what the active table wants to tell.
    fn show_notice(&mut self) {
        if let Some(View::Grid(grid)) = self.tab_mut().map(|t| &mut t.view)
            && let Some(text) = grid.take_notice()
        {
            self.say(&text);
        }
    }

    pub fn say(&mut self, text: &str) {
        self.toast = Some((text.to_owned(), Instant::now()));
        self.window.set_toast_timer();
        self.redraw();
    }

    pub fn toast_timeout(&mut self) {
        if self
            .toast
            .as_ref()
            .is_some_and(|t| t.1.elapsed() > Duration::from_millis(3500))
        {
            self.toast = None;
            self.redraw();
        }
    }

    // ---- Navigation

    fn place(&self) -> Option<(PathBuf, usize, usize)> {
        let tab = self.tab()?;
        let View::Editor(editor) = &tab.view else {
            return Some((tab.path.clone()?, 0, 0));
        };

        let head = editor.buffer.primary().head;
        let line = editor.buffer.line_of(head);

        Some((tab.path.clone()?, line, head - editor.buffer.line_start(line)))
    }

    fn remember_place(&mut self) {
        if let Some(place) = self.place() {
            self.back.push(place);
            self.forward.clear();
        }
    }

    /// Opens a place and remembers the current one for "Go back".
    pub fn jump(&mut self, path: &Path, line: usize, column: usize) {
        self.remember_place();
        self.open(path, Some((line, Spot::Bytes(column..column))));
    }

    fn go_back(&mut self, forward: bool) {
        let from = if forward {
            &mut self.forward
        } else {
            &mut self.back
        };
        let Some((path, line, column)) = from.pop() else {
            return;
        };

        if let Some(place) = self.place() {
            let to = if forward {
                &mut self.back
            } else {
                &mut self.forward
            };
            to.push(place);
        }

        self.open(&path, Some((line, Spot::Bytes(column..column))));
    }

    fn go_to_definition(&mut self, at: Option<usize>) {
        let root = self.root.clone();
        let proxy = self.proxy.clone();
        self.definition_cancel.store(true, Ordering::Relaxed);
        self.definition_cancel = Arc::default();
        let cancel = self.definition_cancel.clone();
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };

        let View::Editor(editor) = &tab.view else {
            return;
        };

        let offset = at.unwrap_or(editor.buffer.primary().head);
        let text = editor.buffer.text();
        let lang = editor.lang();
        let path = tab.path.clone().unwrap_or_default();
        let Some(range) = definition::word_at(lang, &text, offset) else {
            return;
        };

        let name = text[range].to_owned();
        // The open folder says nothing about a file from another place.
        let root = root
            .filter(|r| path.as_os_str().is_empty() || path.starts_with(r))
            .or_else(|| git::find_root(&path));
        spawn("definition", move || {
            let places = definition::find(root.as_deref(), &path, lang, &text, offset, &cancel);
            proxy.send(Msg::Definitions(cancel, name, places));
        });
    }

    fn show_definitions(&mut self, name: &str, places: Vec<Location>) {
        match places.as_slice() {
            [] => self.say(&format!("No definition found for \"{name}\".")),
            [place] => self.jump(&place.path.clone(), place.line, place.column),
            _ => {
                let root = self.root.clone();
                self.palette = Some(Palette::definitions(places, root.as_deref()));
            }
        }
    }

    fn show_palette(&mut self, kind: PaletteKind) {
        let palette = match kind {
            PaletteKind::Files => {
                self.refresh_files();
                Palette::files(self.files.clone())
            }
            PaletteKind::Commands => Palette::commands(),
            PaletteKind::Symbols => {
                let Some(editor) = self.editor() else {
                    return;
                };

                Palette::symbols(editor.lang(), &editor.buffer.text())
            }
            PaletteKind::Line => Palette::line(),
            PaletteKind::Definitions | PaletteKind::Choice | PaletteKind::Name => return,
        };
        self.palette = Some(palette);
        self.redraw();
    }

    fn refresh_files(&mut self) {
        let Some(root) = self.root.clone() else {
            return;
        };

        self.files_cancel.store(true, Ordering::Relaxed);
        self.files_cancel = Arc::default();
        let (cancel, proxy) = (self.files_cancel.clone(), self.proxy.clone());
        spawn("files", move || {
            let files = search::list_files(&root, &cancel);

            if !cancel.load(Ordering::Relaxed) {
                proxy.send(Msg::Files(root, files));
            }
        });
    }

    fn accept_palette(&mut self, index: usize) {
        let Some(palette) = self.palette.take() else {
            return;
        };

        self.redraw();

        match palette.kind {
            PaletteKind::Files => {
                if let (Some(root), Some(file)) = (self.root.clone(), palette.file(index)) {
                    let mut path = root;
                    path.extend(file.split('/'));
                    let place = search::split_place(&palette.input.text).1;
                    self.remember_place();
                    self.open(
                        &path,
                        place.map(|(line, column)| (line - 1, Spot::Column(column - 1))),
                    );
                }
            }
            PaletteKind::Commands => {
                if let Some(cmd) = palette.command(index) {
                    self.run(cmd);
                }
            }
            PaletteKind::Definitions => {
                if let Some(place) = palette.place(index) {
                    self.jump(&place.path, place.line, place.column);
                }
            }
            PaletteKind::Symbols => {
                if let (Some((line, column)), Some((path, ..))) = (palette.symbol(index), self.place()) {
                    self.jump(&path, line, column);
                } else if let (Some((line, column)), Some(editor)) = (palette.symbol(index), self.editor()) {
                    editor.go_to(line, Spot::Bytes(column..column));
                }
            }
            PaletteKind::Line => {
                let text = format!(":{}", palette.input.text.trim());
                let Some((line, column)) = search::split_place(&text).1 else {
                    return;
                };

                match self.tabs.get_mut(self.active).map(|t| &mut t.view) {
                    Some(View::Editor(editor)) => editor.go_to(line - 1, Spot::Column(column - 1)),
                    Some(View::Grid(grid)) => {
                        let last = grid.column_count().saturating_sub(1);
                        grid.select(line as u64 - 1, (column - 1).min(last));
                    }
                    _ => {}
                }
            }
            PaletteKind::Choice => {
                if let Some(action) = palette.choice(index) {
                    self.act(action);
                }
            }
            PaletteKind::Name => {
                if let Some((op, path)) = palette.name_for {
                    self.finish_file_op(op, &path, &palette.input.text);
                }
            }
        }
    }

    pub fn start_search(&mut self) {
        let Some(root) = self.root.clone() else {
            self.say("Open a folder first (Ctrl+K).");
            return;
        };

        self.ui.hits.clear();
        let Some((job, query, cancel)) = self.sidebar.start_search() else {
            return;
        };

        let open: HashMap<PathBuf, _> = self
            .tabs
            .iter()
            .filter(|t| !t.is_diff)
            .filter_map(|t| match (&t.view, &t.path) {
                (View::Editor(e), Some(path)) => Some((path.clone(), e.buffer.snapshot())),
                _ => None,
            })
            .collect();
        let proxy = self.proxy.clone();
        spawn("search", move || {
            let result = search::search(&root, &query, &open, &cancel, &|found| {
                proxy.send(Msg::Found(job, found));
            });
            proxy.send(Msg::SearchDone(job, result.err()));
        });
    }

    fn next_result(&mut self, forward: bool) {
        match self.sidebar.next_match(forward) {
            Some(row) => {
                self.settings.sidebar = true;
                self.sidebar_row(row);
            }
            None => self.say("Search in the project first (Ctrl+Shift+F)."),
        }
    }

    /// `old` is the name of the file in the last commit when it is another one.
    fn show_diff(&mut self, path: &Path, old: Option<String>) {
        let title = format!("{} (changes)", file_title(path));

        if let Some(index) = self
            .tabs
            .iter()
            .position(|t| t.is_diff && t.path.as_deref() == Some(path))
        {
            self.remove_tab(index);
        }

        if self
            .tabs
            .iter()
            .any(|t| t.path.as_deref() == Some(path) && matches!(&t.view, View::Grid(g) if g.is_dirty()))
        {
            self.say("Save the table first. Kilat compares the saved file.");
            return;
        }

        // Unsaved text counts too.
        let open = self.tabs.iter().find_map(|t| match &t.view {
            View::Editor(e) if t.path.as_deref() == Some(path) => Some(e.buffer.rope().clone()),
            _ => None,
        });
        let mut tab = self.new_tab(Some(path.to_owned()), title, View::Loading);
        tab.is_diff = true;
        let id = tab.id;
        self.add_tab(tab);
        let (path, proxy) = (path.to_owned(), self.proxy.clone());
        spawn("diff", move || {
            proxy.send(Msg::Diff(id, compare(&path, old, open).map(Box::new)));
        });
    }

    // ---- Commands

    pub fn run(&mut self, cmd: Cmd) {
        self.definition_cancel.store(true, Ordering::Relaxed);

        match cmd {
            Cmd::NewFile => {
                let mut buffer = Buffer::new("", Lang::Plain);
                buffer.tab_width = self.settings.tab_width;
                let editor = Editor::new(buffer, Lang::Plain, true);
                let tab = self.new_tab(None, "Untitled".into(), View::Editor(Box::new(editor)));
                self.add_tab(tab);
            }
            Cmd::OpenFile => {
                for path in self.window.open_dialog(self.root.as_deref()) {
                    self.open(&path, None);
                }
            }
            Cmd::OpenFolder => {
                if let Some(path) = self.window.folder_dialog(self.root.as_deref()) {
                    self.open_folder(&path);
                }
            }
            Cmd::OpenRecent => self.choose_recent(),
            Cmd::Save => {
                self.save_tab(self.active, SaveRequest::default());
            }
            Cmd::SaveAs => {
                let request = SaveRequest {
                    ask_name: true,
                    ..Default::default()
                };
                self.save_tab(self.active, request);
            }
            Cmd::CloseTab => self.close_tab(self.active),
            Cmd::CloseOthers => {
                let keep = self.tab().map(|t| t.id);
                self.close_tabs(|t| Some(t.id) != keep);
            }
            Cmd::CloseAll => self.close_tabs(|_| true),
            Cmd::ReopenTab => {
                if let Some(path) = self.closed.pop() {
                    self.open(&path, None);
                }
            }
            Cmd::NextTab | Cmd::PreviousTab => {
                let count = self.tabs.len();

                if count > 1 {
                    let step = if cmd == Cmd::NextTab { 1 } else { count - 1 };
                    self.select_tab((self.active + step) % count);
                }
            }
            Cmd::QuickOpen if self.root.is_none() => self.run(Cmd::OpenFile),
            Cmd::QuickOpen => self.show_palette(PaletteKind::Files),
            Cmd::Commands => self.show_palette(PaletteKind::Commands),
            Cmd::GoToLine => self.show_palette(PaletteKind::Line),
            Cmd::GoToSymbol => self.show_palette(PaletteKind::Symbols),
            Cmd::Find | Cmd::Replace => self.show_find(cmd == Cmd::Replace),
            Cmd::FindNext | Cmd::FindPrevious => self.find_next(cmd == Cmd::FindNext, false),
            Cmd::ProjectSearch | Cmd::ProjectReplace => {
                let selected = self.selected_text();
                self.settings.sidebar = true;
                self.sidebar.show_replace |= cmd == Cmd::ProjectReplace;
                self.sidebar.show_search(selected.as_deref());
                self.focus = Focus::Search;

                if selected.is_some() {
                    self.start_search();
                }
            }
            Cmd::NextResult | Cmd::PreviousResult => self.next_result(cmd == Cmd::NextResult),
            Cmd::ShowFiles => self.show_sidebar(SidebarMode::Files),
            Cmd::ShowChanges => {
                self.refresh_status();
                self.show_sidebar(SidebarMode::Changes);
            }
            Cmd::ToggleSidebar => self.settings.sidebar = !self.settings.sidebar,
            Cmd::GoToDefinition => self.go_to_definition(None),
            Cmd::Back => self.go_back(false),
            Cmd::Forward => self.go_back(true),
            Cmd::NextChange | Cmd::PreviousChange => {
                let forward = cmd == Cmd::NextChange;

                match self.tab_mut().map(|t| &mut t.view) {
                    Some(View::Diff(diff)) => diff.go_to_change(forward),
                    Some(View::Editor(editor)) => {
                        if !editor.go_to_change(forward) {
                            self.say("This file has no changes.");
                        }
                    }
                    _ => {}
                }
            }
            Cmd::ShowDiff => {
                if let Some(path) = self.tab().filter(|t| !t.is_diff).and_then(|t| t.path.clone()) {
                    let old = self.old_name(&path);
                    self.show_diff(&path, old);
                }
            }
            Cmd::ToggleTheme => {
                let dark = !self.ui.theme.dark;
                self.settings.theme = if dark { "dark" } else { "light" }.into();
                self.apply_theme();
            }
            Cmd::ZoomIn => self.zoom(self.ui.code_size + 1.0),
            Cmd::ZoomOut => self.zoom(self.ui.code_size - 1.0),
            Cmd::ZoomReset => self.zoom(crate::settings::FONT_SIZE),
            Cmd::OpenAsText => {
                let active = self.active;

                if let Some(tab) = self
                    .tab_mut()
                    .filter(|t| matches!(&t.view, View::Grid(g) if !g.is_dirty() && !g.is_saving()))
                {
                    tab.as_text = true;
                    self.load_tab(active);
                }
            }
            Cmd::ShowInExplorer => {
                if let Some(path) = self.tab().and_then(|t| t.path.clone()).or(self.root.clone()) {
                    self.window.show_in_explorer(&path);
                }
            }
            Cmd::CopyPath | Cmd::CopyRelativePath => {
                if let Some(path) = self.tab().and_then(|t| t.path.clone()) {
                    self.copy_path(&path, cmd == Cmd::CopyRelativePath);
                }
            }
            Cmd::ChangeLanguage | Cmd::ChangeEol | Cmd::ChangeEncoding | Cmd::ChangeIndent => {
                self.choose_for_file(cmd);
            }
            Cmd::OpenSettings => self.open_settings(),
            Cmd::CheckForUpdate => self.check_for_update(true),
            Cmd::Update => self.offer_update(),
            Cmd::Quit => self.try_quit(),
            _ => self.run_in_view(cmd),
        }

        self.leave_hidden_search();
        self.redraw();
    }

    /// Typed text must never go into a search field that is not on the screen.
    fn leave_hidden_search(&mut self) {
        let shown = match self.focus {
            Focus::Search | Focus::SearchReplace | Focus::SearchFiles => {
                self.settings.sidebar && self.sidebar.mode == SidebarMode::Search
            }
            Focus::Sidebar => self.settings.sidebar,
            _ => true,
        };

        if !shown {
            self.focus = Focus::View;
        }
    }

    fn show_sidebar(&mut self, mode: SidebarMode) {
        // A second press hides it again.
        let shown = self.settings.sidebar && self.sidebar.mode == mode;
        self.settings.sidebar = !shown;
        self.sidebar.mode = mode;
        self.focus = if shown { Focus::View } else { Focus::Sidebar };
    }

    pub fn apply_theme(&mut self) {
        self.ui.theme = if self.settings.is_dark() { &DARK } else { &LIGHT };
        self.window.set_dark(self.ui.theme.dark);
        self.redraw();
    }

    fn zoom(&mut self, size: f32) {
        self.ui.code_size = size.clamp(7.0, 40.0);
        self.settings.font_size = self.ui.code_size;
        self.ui.text.clear();

        for tab in &mut self.tabs {
            if let View::Editor(editor) = &mut tab.view {
                editor.set_wrap(editor.wraps());
            }
        }
    }

    fn run_in_view(&mut self, cmd: Cmd) {
        let window = self.window;
        // False when another program holds the clipboard. Then nothing may be cut.
        let mut copied = true;

        // The clipboard keys belong to a text field while it has the focus.
        if let Some(input) = self.focused_input() {
            let mut changed = false;

            match cmd {
                Cmd::Copy => copied = window.set_clipboard(input.selected()),
                Cmd::Cut => {
                    copied = window.set_clipboard(input.selected());

                    if copied {
                        changed = !input.selected().is_empty();
                        input.insert("");
                    }
                }
                Cmd::Paste => {
                    if let Some(text) = window.clipboard() {
                        input.insert(&text);
                        changed = true;
                    }
                }
                Cmd::SelectAll => input.select_all(),
                _ => {}
            }

            if changed {
                self.input_changed();
            }

            self.check_copy(copied);
            return;
        }

        let ui = &mut self.ui;
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };

        let editor = match &mut tab.view {
            View::Editor(editor) => editor,
            View::Grid(grid) => {
                match cmd {
                    Cmd::Copy => {
                        if let Some(text) = grid.copy() {
                            copied = window.set_clipboard(&text);
                        }
                    }
                    Cmd::Paste => {
                        if let Some(text) = window.clipboard() {
                            grid.paste(&text);
                        }
                    }
                    Cmd::Undo => grid.undo(),
                    Cmd::Redo => grid.redo(),
                    Cmd::SelectAll => grid.select_all(),
                    _ => {}
                }

                self.show_notice();
                self.check_copy(copied);
                return;
            }
            View::Doc(doc) => {
                match cmd {
                    Cmd::Copy => copied = window.set_clipboard(&doc.copy()),
                    Cmd::SelectAll => doc.select_all(),
                    _ => {}
                }

                self.check_copy(copied);
                return;
            }
            _ => return,
        };
        let lang = editor.lang();
        let buffer = &mut editor.buffer;

        match cmd {
            Cmd::ToggleComment => buffer.toggle_comment(lang),
            Cmd::SelectNext => buffer.select_next_occurrence(),
            Cmd::CaretAbove => editor.add_caret(ui, false),
            Cmd::CaretBelow => editor.add_caret(ui, true),
            Cmd::MoveLineUp => buffer.move_lines(false),
            Cmd::MoveLineDown => buffer.move_lines(true),
            Cmd::Duplicate => buffer.duplicate(false),
            Cmd::DuplicateAbove => buffer.duplicate(true),
            Cmd::SelectAllOccurrences => {
                if !buffer.select_all_occurrences() {
                    self.say(&format!("Only {MAX_CARETS} places are selected. There are more."));
                    return;
                }
            }
            Cmd::SelectLine => buffer.select_lines(),
            Cmd::JoinLines => buffer.join_lines(),
            Cmd::SortLines => buffer.sort_lines(),
            Cmd::TrimSpaces => buffer.trim_trailing_spaces(),
            Cmd::UpperCase => buffer.change_text(str::to_uppercase),
            Cmd::LowerCase => buffer.change_text(str::to_lowercase),
            Cmd::GoToBracket => buffer.go_to_bracket(),
            Cmd::DeleteLine => buffer.delete_lines(),
            Cmd::Undo => {
                buffer.undo();
            }
            Cmd::Redo => {
                buffer.redo();
            }
            Cmd::Cut => {
                copied = window.set_clipboard(&buffer.copy_text());

                if copied {
                    buffer.cut();
                }
            }
            Cmd::Copy => {
                copied = window.set_clipboard(&buffer.copy_text());
                self.check_copy(copied);
                return;
            }
            Cmd::Paste => {
                if let Some(text) = window.clipboard() {
                    buffer.insert(&text);
                }
            }
            Cmd::SelectAll => {
                let end = buffer.len();
                buffer.set_sels(vec![Sel::new(0, end)]);
                return;
            }
            Cmd::ToggleWrap => {
                let wrap = !editor.wraps();
                editor.set_wrap(wrap);
                self.settings.wrap = wrap;
                return;
            }
            _ => return,
        }

        editor.reveal_caret();
        self.check_copy(copied);
    }

    fn check_copy(&mut self, copied: bool) {
        if !copied {
            self.say(
                "Nothing was copied. Another program uses the clipboard, or the text has NUL characters.",
            );
        }
    }

    // ---- Find

    fn selected_text(&self) -> Option<String> {
        let View::Editor(editor) = &self.tab()?.view else {
            return None;
        };

        let range = editor.buffer.primary().range();

        if range.is_empty() || range.len() > 200 {
            return None;
        }

        Some(editor.buffer.slice(range)).filter(|t| !t.contains('\n'))
    }

    fn show_find(&mut self, replace: bool) {
        if !matches!(
            self.tab().map(|t| &t.view),
            Some(View::Editor(_) | View::Grid(_) | View::Doc(_))
        ) {
            return;
        }

        let selected = self.selected_text();
        let mut is_editor = false;

        if let Some(editor) = self.editor() {
            is_editor = true;
            let range = editor.buffer.primary().range();

            // Several selected lines are a place to search, not a text to find.
            if editor.buffer.line_of(range.start) != editor.buffer.line_of(range.end) {
                editor.set_scope(Some(range));
            }
        }

        let bar = self.find.get_or_insert_default();
        bar.show_replace = replace && is_editor;

        if let Some(text) = selected {
            bar.query.set(&text);
        }

        bar.query.select_all();
        self.focus = Focus::Find;
        self.update_find();
    }

    /// Drops the answer of a search that runs in a table.
    fn cancel_find(&mut self) {
        self.find_cancel.store(true, Ordering::Relaxed);
        self.find_later = None;
    }

    fn close_find(&mut self) {
        self.cancel_find();
        self.find = None;
        self.focus = Focus::View;

        for tab in &mut self.tabs {
            if let View::Editor(editor) = &mut tab.view {
                editor.update_found(None);
                editor.buffer.scope = None;
            }
        }
    }

    fn update_find(&mut self) {
        self.cancel_find();

        if let Some(bar) = &mut self.find {
            bar.compile();
        }

        self.redraw();
    }

    fn find_next(&mut self, forward: bool, stay: bool) {
        let Some(pattern) = self.find.as_ref().and_then(|f| f.pattern.clone()) else {
            if self.find.is_none() {
                self.show_find(false);
            }

            return;
        };

        let proxy = self.proxy.clone();
        let ui = &mut self.ui;
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };

        match &mut tab.view {
            View::Editor(editor) => {
                editor.update_found(Some(&pattern));
                editor.find_next(forward, stay);
            }
            View::Doc(doc) => {
                if !doc.find(ui, &pattern, forward, stay) {
                    self.say("Nothing found.");
                }
            }
            View::Grid(grid) => {
                self.find_cancel.store(true, Ordering::Relaxed);
                self.find_cancel = Arc::default();
                self.find_later = None;
                let (cancel, id) = (self.find_cancel.clone(), tab.id);

                if grid.is_sheet_loading() {
                    self.find_later = Some((id, forward));
                    self.say("The search starts when the sheet is loaded.");
                    return;
                }

                let search = grid.finder(pattern, forward);
                spawn("find", move || {
                    let place = search(&cancel);
                    proxy.send(Msg::GridFound(id, cancel, place));
                });
            }
            _ => {}
        }
    }

    fn replace(&mut self, all: bool) {
        let Some(bar) = &self.find else {
            return;
        };

        let (Some(pattern), with, expand) = (
            bar.pattern.clone(),
            bar.replace.text.clone(),
            bar.query_options.regex,
        ) else {
            return;
        };

        let Some(editor) = self.editor() else {
            return;
        };

        editor.update_found(Some(&pattern));
        let replacer = Replacer {
            pattern: pattern.clone(),
            with,
            expand,
        };
        let Some(done) = editor.replace(&replacer, all) else {
            self.say("Nothing was replaced. The text would become too large.");
            return;
        };
        editor.update_found(Some(&pattern));

        if all {
            self.say(&format!("Replaced {}.", count(done, "match", "matches")));
        } else if let Some(editor) = self.editor() {
            editor.find_next(true, done > 0);
        }
    }

    // ---- Dialogs and quitting

    fn modal_button(&mut self, index: usize) {
        let Some(modal) = self.modal.take() else {
            return;
        };

        self.redraw();
        self.modal = self.waiting.pop_front();
        let Some((_, action)) = modal.buttons.into_iter().nth(index) else {
            return;
        };

        let find = |app: &Self, id| app.tabs.iter().position(|t| t.id == id);

        match action {
            ModalAction::Cancel => {
                self.deleting = None;
                self.plan = None;
                self.stay_open();
            }
            ModalAction::Delete => self.delete(),
            ModalAction::ReplaceInProject => self.replace_in_project(),
            ModalAction::Update(release) => self.install_update(release),
            ModalAction::ShowRelease => self.window.open_link(crate::update::PAGE),
            ModalAction::Restart => {
                self.restarts = true;
                self.try_quit();
            }
            ModalAction::Dismiss => {}
            ModalAction::SaveAndClose(id) => {
                self.close_when_saved(id);

                if let Some(index) = find(self, id) {
                    self.save_tab(index, SaveRequest::default());
                }
            }
            ModalAction::DiscardAndClose(id) => {
                if let Some(index) = find(self, id) {
                    self.remove_tab(index);
                }
            }
            ModalAction::Save(id, request) => {
                if let Some(index) = find(self, id) {
                    self.save_tab(index, request);
                }
            }
            ModalAction::Reload(id) => {
                self.stay_open();

                if let Some(index) = find(self, id) {
                    self.reload(index);
                }
            }
        }

        if self.quitting && self.modal.is_none() && self.closing.is_empty() {
            self.try_quit();
        }
    }

    /// Asks about each unsaved file, then closes the window.
    pub fn try_quit(&mut self) {
        if !self.quitting {
            // Remember the tabs before the questions close some of them.
            self.remember_tabs();
        }

        self.quitting = true;

        // A save that still runs calls this again when it is done.
        let is_saving = |t: &Tab| matches!(&t.view, View::Grid(g) if g.is_saving());

        if self.modal.is_some() || !self.closing.is_empty() || self.tabs.iter().any(is_saving) {
            return;
        }

        // Half of the files would be changed. The end of that work calls this again.
        if self.is_changing() {
            self.say("Kilat closes when all files are changed.");
            return;
        }

        match self.tabs.iter().position(Tab::is_dirty) {
            Some(index) => self.close_tab(index),
            None => {
                self.quit = true;
                self.window.close();
            }
        }
    }

    fn remember_tabs(&mut self) {
        self.settings.folder = self.root.clone();
        self.settings.files = self
            .tabs
            .iter()
            .filter(|t| !t.is_diff)
            .filter_map(|t| t.path.clone())
            .collect();
        self.settings.active = self
            .tab()
            .and_then(|t| t.path.as_ref())
            .and_then(|p| self.settings.files.iter().position(|f| f == p))
            .unwrap_or(0);
    }

    /// Writes all unsaved text to a folder, because the program has to end. Returns the files, and the
    /// titles of the tabs that could not be written.
    pub fn rescue(&self, folder: &Path) -> (Vec<PathBuf>, Vec<String>) {
        let _ = std::fs::create_dir_all(folder);
        let time = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut files = Vec::new();
        let mut failed = Vec::new();

        for tab in self.tabs.iter().filter(|t| t.is_dirty()) {
            // The time, the program and the tab make the name unique.
            let name = format!("{time}-{}-{}-{}", std::process::id(), tab.id, tab.title);
            let (name, bytes) = match &tab.view {
                View::Editor(editor) => {
                    let text = || editor.buffer.text().into_bytes();
                    (name, editor.buffer.encode().unwrap_or_else(text))
                }
                // The whole table can be very large, so only the changed rows are kept.
                View::Grid(grid) => (
                    format!("{name}.changed-rows.csv"),
                    grid.unsaved_rows().into_bytes(),
                ),
                _ => continue,
            };
            let path = folder.join(name);

            match files::write(&path, Expect::Version(None), &bytes) {
                Ok(_) => files.push(path),
                Err(_) => failed.push(tab.title.clone()),
            }
        }

        (files, failed)
    }

    /// Windows shuts down: keeps unsaved text for the next start. False when that is not possible.
    pub fn prepare_shutdown(&mut self, folder: &Path) -> bool {
        self.remember_tabs();
        let (files, failed) = self.rescue(folder);
        self.settings.files.extend(files);
        let is_saving = |t: &Tab| matches!(&t.view, View::Grid(g) if g.is_saving());

        self.settings.save() && failed.is_empty() && !self.is_changing() && !self.tabs.iter().any(is_saving)
    }

    // ---- Input

    fn focused_input(&mut self) -> Option<&mut Input> {
        if let Some(palette) = &mut self.palette {
            return Some(&mut palette.input);
        }

        match self.focus {
            Focus::Search => Some(&mut self.sidebar.query),
            Focus::SearchReplace => Some(&mut self.sidebar.replace),
            Focus::SearchFiles => Some(&mut self.sidebar.filter),
            Focus::Sidebar => None,
            Focus::Find => self.find.as_mut().map(|f| &mut f.query),
            Focus::Replace => self.find.as_mut().map(|f| &mut f.replace),
            Focus::View => match self.tabs.get_mut(self.active).map(|t| &mut t.view) {
                Some(View::Grid(grid)) => grid.input(),
                _ => None,
            },
        }
    }

    fn input_changed(&mut self) {
        if let Some(palette) = &mut self.palette {
            palette.update();
        } else if matches!(self.focus, Focus::Search | Focus::SearchFiles) {
            self.start_search();
        } else if self.focus == Focus::Find {
            self.update_find();

            if self.editor().is_some() {
                self.find_next(true, true);
            }
        }

        self.redraw();
    }

    pub fn redraw(&self) {
        self.window.redraw(None);
    }

    fn show_caret(&mut self) {
        self.ui.caret_on = true;
        self.window.restart_blink();
    }

    pub fn blink(&mut self) {
        self.ui.caret_on = !self.ui.caret_on;
        self.window.redraw(Some(self.ui.caret_rect));
    }

    /// Handles a key. False when Windows should turn it into a character.
    pub fn key(&mut self, key: VIRTUAL_KEY, mods: Mods) -> bool {
        self.show_caret();

        if let Some(modal) = &self.modal {
            match key {
                VK_ESCAPE => {
                    let cancel = modal.buttons.iter().position(|b| b.1 == ModalAction::Cancel);
                    self.modal_button(cancel.unwrap_or(modal.buttons.len() - 1));
                }
                VK_RETURN => self.modal_button(modal.default),
                _ => {}
            }

            return true;
        }

        if self.menu.is_some() {
            self.menu_open_key(key);
            return true;
        }

        if self.palette.is_some() && self.palette_key(key) {
            return true;
        }

        if key == VK_CONTROL {
            self.update_link(true);
            return false;
        }

        // The user moved on, so a late answer must not take them elsewhere.
        if ![VK_SHIFT, VK_MENU].contains(&key) {
            self.definition_cancel.store(true, Ordering::Relaxed);
        }

        if mods.ctrl && !mods.shift && !mods.alt && (VK_1.0..=VK_9.0).contains(&key.0) {
            self.palette = None;
            // As in a browser, 9 is the last tab.
            let index = if key == VK_9 {
                usize::MAX
            } else {
                (key.0 - VK_1.0) as usize
            };

            if index == usize::MAX || index < self.tabs.len() {
                self.select_tab(index);
            }

            return true;
        }

        if mods.alt && !mods.ctrl && !mods.shift && self.option_key(key) {
            return true;
        }

        let is_menu_key = key == VK_APPS || (key == VK_F10 && mods.shift);

        if is_menu_key && self.focused_input().is_none() {
            self.menu_key();
            return true;
        }

        if let Some(cmd) = shortcut(key, mods) {
            // Undo and the other editing keys never reach the text behind an open palette.
            let own = matches!(cmd, Cmd::Copy | Cmd::Cut | Cmd::Paste | Cmd::SelectAll);

            let in_rows = self.focus == Focus::Sidebar && self.palette.is_none();

            if Self::is_view_command(cmd) && !own && self.focused_input().is_some()
                || in_rows && (own || Self::is_view_command(cmd))
            {
                return true;
            }

            if self.palette.is_some() && !own {
                self.palette = None;
            }

            self.run(cmd);
            return true;
        }

        if key == VK_ESCAPE {
            self.escape();
            return true;
        }

        if self.focused_input().is_some() {
            return self.input_key(key, mods);
        }

        if self.focus == Focus::Sidebar {
            return self.sidebar_key(key);
        }

        self.view_key(key, mods)
    }

    /// The switches of the search that has the focus.
    fn option_key(&mut self, key: VIRTUAL_KEY) -> bool {
        let option = match key {
            VK_C => SearchOption::Case,
            VK_W => SearchOption::Word,
            VK_R => SearchOption::Regex,
            VK_L if self.find.is_some() => {
                self.act(Action::FindInSelection);
                return true;
            }
            _ => return false,
        };

        match self.focus {
            Focus::Find | Focus::Replace => self.act(Action::FindOption(option)),
            Focus::Search | Focus::SearchReplace | Focus::SearchFiles => {
                self.act(Action::SearchOption(option));
            }
            _ => return false,
        }

        true
    }

    fn menu_open_key(&mut self, key: VIRTUAL_KEY) {
        let Some(menu) = &mut self.menu else {
            return;
        };

        match key {
            VK_UP => menu.step(-1),
            VK_DOWN => menu.step(1),
            VK_RETURN => {
                if let Some(row) = menu.selected {
                    self.act(Action::MenuRow(row));
                }
            }
            VK_SHIFT | VK_CONTROL | VK_MENU | VK_F10 => {}
            _ => self.menu = None,
        }

        self.redraw();
    }

    /// A key for the rows of the side bar.
    fn sidebar_key(&mut self, key: VIRTUAL_KEY) -> bool {
        const PAGE: isize = 20;
        let row = self.sidebar.current();

        match key {
            VK_UP => {
                if !self.sidebar.step(-1) && self.sidebar.mode == SidebarMode::Search {
                    self.focus = Focus::Search;
                }
            }
            VK_DOWN => {
                self.sidebar.step(1);
            }
            VK_PRIOR => {
                self.sidebar.step(-PAGE);
            }
            VK_NEXT => {
                self.sidebar.step(PAGE);
            }
            VK_HOME => {
                self.sidebar.go_to_end(false);
            }
            VK_END => {
                self.sidebar.go_to_end(true);
            }
            VK_LEFT | VK_RIGHT => self.sidebar.arrow(key == VK_RIGHT),
            VK_RETURN => {
                if let Some(row) = row {
                    self.sidebar_row(row);
                }
            }
            VK_F2 | VK_DELETE if self.sidebar.mode == SidebarMode::Files => {
                let op = if key == VK_F2 {
                    FileOp::Rename
                } else {
                    FileOp::Delete
                };

                if let Some((path, _)) = row.and_then(|r| self.sidebar.file_at(r)) {
                    self.start_file_op(op, path);
                }
            }
            _ => return false,
        }

        self.redraw();

        true
    }

    fn is_view_command(cmd: Cmd) -> bool {
        use Cmd::*;

        matches!(
            cmd,
            Undo | Redo
                | ToggleComment
                | SelectNext
                | SelectAllOccurrences
                | SelectLine
                | MoveLineUp
                | MoveLineDown
                | Duplicate
                | DuplicateAbove
                | DeleteLine
                | JoinLines
                | GoToBracket
                | CaretAbove
                | CaretBelow
        )
    }

    fn palette_key(&mut self, key: VIRTUAL_KEY) -> bool {
        let Some(palette) = &mut self.palette else {
            return false;
        };

        match key {
            VK_ESCAPE => self.palette = None,
            VK_UP => palette.step(-1),
            VK_DOWN => palette.step(1),
            VK_PRIOR => palette.step(-10),
            VK_NEXT => palette.step(10),
            VK_RETURN => {
                let selected = palette.selected;
                self.accept_palette(selected);
            }
            _ => return false,
        }

        self.redraw();

        true
    }

    fn escape(&mut self) {
        if let Some(Tab {
            view: View::Grid(grid),
            ..
        }) = self.tabs.get_mut(self.active)
            && self.focus == Focus::View
            && grid.input().is_some()
        {
            grid.cancel_edit();
        } else if self.find.is_some() {
            self.close_find();
        } else if self.focus != Focus::View {
            self.focus = Focus::View;
        } else if let Some(editor) = self.editor() {
            let head = editor.buffer.primary();
            let keep = if editor.buffer.sels().len() > 1 {
                head
            } else {
                Sel::caret(head.head)
            };
            editor.buffer.set_sels(vec![keep]);
        }

        self.redraw();
    }

    fn input_key(&mut self, key: VIRTUAL_KEY, mods: Mods) -> bool {
        let in_cell = self.focus == Focus::View && self.palette.is_none();

        if in_cell && matches!(key, VK_RETURN | VK_TAB | VK_UP | VK_DOWN) {
            return self.view_key(key, mods);
        }

        match key {
            VK_RETURN => {
                match self.focus {
                    Focus::Find => self.find_next(!mods.shift, false),
                    Focus::Replace => self.replace(mods.ctrl),
                    Focus::Search | Focus::SearchFiles => self.start_search(),
                    Focus::SearchReplace => self.ask_replace(),
                    Focus::View | Focus::Sidebar => {}
                }

                self.redraw();
                return true;
            }
            VK_TAB => {
                let fields: &[Focus] = match self.focus {
                    Focus::Find | Focus::Replace if self.find.as_ref().is_some_and(|f| f.show_replace) => {
                        &[Focus::Find, Focus::Replace]
                    }
                    Focus::Search | Focus::SearchReplace | Focus::SearchFiles => {
                        if self.sidebar.show_replace {
                            &[Focus::Search, Focus::SearchReplace, Focus::SearchFiles]
                        } else {
                            &[Focus::Search, Focus::SearchFiles]
                        }
                    }
                    _ => &[],
                };

                if let Some(at) = fields.iter().position(|f| *f == self.focus)
                    && self.palette.is_none()
                {
                    let step = if mods.shift { fields.len() - 1 } else { 1 };
                    self.focus = fields[(at + step) % fields.len()];
                    self.redraw();
                }

                return true;
            }
            VK_DOWN
                if matches!(
                    self.focus,
                    Focus::Search | Focus::SearchReplace | Focus::SearchFiles
                ) && self.palette.is_none() =>
            {
                self.focus = Focus::Sidebar;

                if self.sidebar.current().is_none() {
                    self.sidebar.step(1);
                }

                self.redraw();
                return true;
            }
            _ => {}
        }

        let edit = match (key, mods.ctrl) {
            (VK_LEFT, false) => EditKey::Left,
            (VK_RIGHT, false) => EditKey::Right,
            (VK_LEFT, true) => EditKey::WordLeft,
            (VK_RIGHT, true) => EditKey::WordRight,
            (VK_HOME, _) => EditKey::Home,
            (VK_END, _) => EditKey::End,
            (VK_BACK, false) => EditKey::Backspace,
            (VK_BACK, true) => EditKey::WordBackspace,
            (VK_DELETE, _) => EditKey::Delete,
            _ => return false,
        };
        let changed = self.focused_input().is_some_and(|i| i.key(edit, mods.shift));

        if changed {
            self.input_changed();
        }

        self.redraw();

        true
    }

    fn view_key(&mut self, key: VIRTUAL_KEY, mods: Mods) -> bool {
        let ui = &mut self.ui;
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return false;
        };

        let used = match &mut tab.view {
            View::Editor(editor) => editor_key(ui, editor, key, mods),
            View::Grid(grid) => grid_key(grid, key, mods),
            View::Doc(_) | View::Diff(_) => {
                let page = ui.canvas.bounds().h as f64 * 0.8;
                let step = match key {
                    VK_UP => -ui.px(48.0) as f64,
                    VK_DOWN => ui.px(48.0) as f64,
                    VK_PRIOR => -page,
                    VK_NEXT | VK_SPACE => page,
                    VK_HOME => -1e12,
                    VK_END => 1e12,
                    _ => return false,
                };

                if let Some(scroll) = tab.scroll() {
                    scroll.wheel(0.0, step, step.abs() < 1e9);
                }

                true
            }
            _ => false,
        };

        if used {
            self.show_notice();
            self.redraw();
        }

        used
    }

    /// Text from the keyboard or the IME.
    pub fn text_input(&mut self, text: &str) {
        if self.modal.is_some() || text.chars().all(char::is_control) {
            return;
        }

        self.show_caret();
        self.definition_cancel.store(true, Ordering::Relaxed);

        if let Some(input) = self.focused_input() {
            input.insert(text);
            self.input_changed();
            return;
        }

        if self.focus == Focus::Sidebar || self.menu.is_some() {
            return;
        }

        match self.tabs.get_mut(self.active).map(|t| &mut t.view) {
            Some(View::Editor(editor)) => {
                editor.buffer.type_text(text);
                editor.reveal_caret();
            }
            Some(View::Grid(grid)) => grid.start_edit(Some(text)),
            _ => {}
        }

        self.show_notice();

        self.redraw();
    }

    // ---- Mouse

    fn hit_at(&self, x: i32, y: i32) -> Option<&crate::ui::Hit> {
        self.ui.hits.iter().rev().find(|h| h.rect.contains(x, y))
    }

    pub fn cursor(&self) -> Cursor {
        match &self.drag {
            Some(Drag::Sidebar | Drag::Column(..)) => return Cursor::SizeH,
            Some(_) => return Cursor::Arrow,
            None => {}
        }

        let link = matches!(self.tab().map(|t| &t.view), Some(View::Editor(e)) if e.link.is_some());

        match self.hit_at(self.ui.mouse.0, self.ui.mouse.1) {
            Some(hit) if hit.action == Action::View && link => Cursor::Hand,
            Some(hit) => hit.cursor,
            None => Cursor::Arrow,
        }
    }

    /// True for the empty part of the title bar, which moves the window.
    pub fn is_caption(&self, x: i32, y: i32) -> bool {
        y < self.title_height() && self.modal.is_none() && self.hit_at(x, y).is_none()
    }

    pub fn is_maximize_button(&self, x: i32, y: i32) -> bool {
        self.hit_at(x, y).is_some_and(|h| h.action == Action::Maximize)
    }

    pub fn mouse_move(&mut self, x: i32, y: i32, mods: Mods) {
        let old = self.ui.mouse;
        self.ui.mouse = (x, y);

        match &mut self.drag {
            Some(Drag::View) => {
                let ui = &mut self.ui;

                match self.tabs.get_mut(self.active).map(|t| &mut t.view) {
                    Some(View::Editor(editor)) => editor.mouse_drag(ui, x, y),
                    Some(View::Grid(grid)) => grid.mouse_drag(ui, x, y),
                    Some(View::Doc(doc)) => doc.mouse_drag(ui, x, y),
                    _ => {}
                }

                self.redraw();
                return;
            }
            Some(Drag::Input(focus, rect)) => {
                let (focus, rect) = (*focus, *rect);
                self.click_input(focus, rect, x, true);
                self.redraw();
                return;
            }
            Some(Drag::Scrollbar(id, vertical, from)) => {
                let (id, vertical) = (*id, *vertical);
                let delta = if vertical { y - from.1 } else { x - from.0 };
                *from = (x, y);
                let min = self.ui.px(MIN_THUMB);

                if let Some(scroll) = self.scroll(id) {
                    scroll.drag(vertical, delta, min);
                }

                self.redraw();
                return;
            }
            Some(Drag::Sidebar) => {
                let width = (x as f32 / self.ui.scale).clamp(160.0, 700.0);
                self.sidebar.width = width;
                self.settings.sidebar_width = width;
                self.redraw();
                return;
            }
            Some(Drag::Column(column, from)) => {
                let delta = x - *from;
                let column = *column;
                *from = x;

                if let Some(Tab {
                    view: View::Grid(grid),
                    ..
                }) = self.tabs.get_mut(self.active)
                {
                    grid.resize_column(&self.ui, column, delta);
                }

                self.redraw();
                return;
            }
            Some(Drag::Tab(from)) => {
                let id = *from;
                let Some(from) = self.tabs.iter().position(|t| t.id == id) else {
                    self.drag = None;
                    return;
                };
                let over = self.ui.hits.iter().rev().find_map(|h| match h.action {
                    Action::SelectTab(i) if h.rect.contains(x, h.rect.y) => Some((i, h.rect)),
                    _ => None,
                });

                if let Some((to, rect)) = over
                    && to != from
                    && to < self.tabs.len()
                    && ((to > from) == (x > rect.x + rect.w / 2))
                {
                    let tab = self.tabs.remove(from);
                    self.tabs.insert(to, tab);
                    self.active = to;
                    self.redraw();
                }

                return;
            }
            None => {}
        }

        self.update_link(mods.ctrl);
        let hovered = self.hit_at(x, y).map(|h| h.rect);

        if hovered != self.hovered || (old.0 < 0 && hovered.is_some()) {
            self.hovered = hovered;
            self.tip_on = false;
            self.window.set_tip_timer(true);
            self.redraw();
        }
    }

    pub fn show_tip(&mut self) {
        self.tip_on = true;
        self.redraw();
    }

    fn hide_tip(&mut self) {
        self.tip_on = false;
        self.window.set_tip_timer(false);
    }

    pub fn mouse_leave(&mut self) {
        self.ui.mouse = (-1, -1);
        self.hovered = None;
        self.hide_tip();
        self.redraw();
    }

    /// Underlines the name under the mouse while Ctrl is down.
    pub fn update_link(&mut self, ctrl: bool) {
        let (x, y) = self.ui.mouse;
        let over = ctrl && self.hit_at(x, y).is_some_and(|h| h.action == Action::View);
        let ui = &mut self.ui;
        let Some(Tab {
            view: View::Editor(editor),
            ..
        }) = self.tabs.get_mut(self.active)
        else {
            return;
        };

        let link = over.then(|| editor.offset_at(ui, x, y)).and_then(|at| {
            let mut text = String::new();
            let start = editor.buffer.line_start(editor.buffer.line_of(at));
            editor.buffer.read_line(editor.buffer.line_of(at), &mut text);
            let word = definition::word_at(editor.lang(), &text, at - start)?;

            Some(word.start + start..word.end + start)
        });

        if editor.link != link {
            editor.link = link;
            self.redraw();
        }
    }

    fn click_input(&mut self, focus: Focus, rect: Rect, x: i32, extend: bool) {
        let input = match (&mut self.palette, focus) {
            (Some(palette), _) => &mut palette.input,
            (_, Focus::Search) => &mut self.sidebar.query,
            (_, Focus::SearchReplace) => &mut self.sidebar.replace,
            (_, Focus::SearchFiles) => &mut self.sidebar.filter,
            (_, Focus::Find | Focus::Replace) => {
                let Some(bar) = &mut self.find else {
                    return;
                };

                if focus == Focus::Find {
                    &mut bar.query
                } else {
                    &mut bar.replace
                }
            }
            _ => return,
        };
        input.click(&mut self.ui, rect, x, extend);
    }

    pub fn mouse_down(&mut self, x: i32, y: i32, clicks: u32, mods: Mods) {
        self.ui.mouse = (x, y);
        self.hide_tip();
        self.show_caret();
        self.definition_cancel.store(true, Ordering::Relaxed);
        let Some((rect, action)) = self.hit_at(x, y).map(|h| (h.rect, h.action.clone())) else {
            return;
        };

        match action {
            Action::View => {
                self.focus = Focus::View;
                let ui = &mut self.ui;

                match self.tabs.get_mut(self.active).map(|t| &mut t.view) {
                    Some(View::Editor(editor)) => {
                        if mods.ctrl && !mods.alt {
                            let at = editor.offset_at(ui, x, y);
                            editor.buffer.set_caret(at);
                            editor.link = None;
                            self.go_to_definition(Some(at));
                            return;
                        }

                        editor.mouse_down(ui, x, y, clicks, mods);
                    }
                    Some(View::Grid(grid)) => grid.mouse_down(ui, x, y, clicks, mods),
                    Some(View::Doc(doc)) => {
                        if let Some(link) = doc.mouse_down(ui, x, y, clicks, mods) {
                            self.window.open_link(&link);
                            return;
                        }
                    }
                    _ => {}
                }

                self.drag = Some(Drag::View);
                self.show_notice();
            }
            Action::Focus(focus) => {
                if self.palette.is_none() {
                    self.focus = focus;
                }

                self.click_input(focus, rect, x, mods.shift);
                self.drag = Some(Drag::Input(focus, rect));
            }
            Action::Scrollbar(id, vertical) => {
                let min = self.ui.px(MIN_THUMB);

                if let Some(scroll) = self.scroll(id) {
                    scroll.press(vertical, (x, y), min);
                }

                self.drag = Some(Drag::Scrollbar(id, vertical, (x, y)));
            }
            Action::SidebarResize => self.drag = Some(Drag::Sidebar),
            Action::ColumnResize(column) => self.drag = Some(Drag::Column(column, x)),
            Action::SelectTab(index) => {
                self.select_tab(index);
                self.drag = self.tab().map(|t| Drag::Tab(t.id));
            }
            // The window buttons act when the mouse goes up, as in every other program.
            Action::Minimize | Action::Maximize | Action::Close => {}
            action => self.act(action),
        }

        self.redraw();
    }

    pub fn act(&mut self, action: Action) {
        match action {
            Action::Cmd(cmd) => self.run(cmd),
            Action::CloseTab(index) => self.close_tab(index),
            Action::Sidebar(mode) => {
                self.sidebar.mode = mode;
                self.leave_hidden_search();
            }
            Action::SidebarRow(row) => {
                self.focus = Focus::Sidebar;
                self.sidebar.set_current(row);
                self.sidebar_row(row);
            }
            Action::PaletteRow(row) => self.accept_palette(row),
            Action::ClosePalette => self.palette = None,
            Action::ModalButton(index) => self.modal_button(index),
            Action::SearchOption(option) => {
                self.sidebar.options.toggle(option);
                self.start_search();
            }
            Action::FindOption(option) => {
                if let Some(bar) = &mut self.find {
                    bar.query_options.toggle(option);
                }

                self.update_find();
            }
            Action::ReplaceOne => self.replace(false),
            Action::ReplaceAll => self.replace(true),
            Action::CloseFind => self.close_find(),
            Action::ToggleReplace => {
                if let Some(bar) = &mut self.find {
                    bar.show_replace = !bar.show_replace;
                    self.focus = if bar.show_replace {
                        Focus::Replace
                    } else {
                        Focus::Find
                    };
                }
            }
            Action::FindInSelection => {
                if let Some(editor) = self.editor() {
                    let range = editor.buffer.primary().range();
                    let scope = Some(range).filter(|r| editor.buffer.scope.is_none() && !r.is_empty());
                    editor.set_scope(scope);
                }

                self.update_find();
            }
            Action::ToggleSearchReplace => {
                self.sidebar.show_replace = !self.sidebar.show_replace;
                self.focus = if self.sidebar.show_replace {
                    Focus::SearchReplace
                } else {
                    Focus::Search
                };
            }
            Action::ReplaceInProject => self.ask_replace(),
            Action::MenuRow(row) => {
                if let Some(action) = self.menu.take().and_then(|m| m.action(row)) {
                    self.act(action);
                }
            }
            Action::CloseMenu => self.menu = None,
            Action::OpenFolder(path) => self.open_folder(&path),
            Action::Open(path) => {
                self.remember_place();
                self.open(&path, None);
            }
            Action::ShowChanges(change) => self.show_diff(&change.path, Some(change.old)),
            Action::Show(path) => self.window.show_in_explorer(&path),
            Action::CopyPath(path, relative) => self.copy_path(&path, relative),
            Action::File(op, path) => self.start_file_op(op, path),
            Action::SetLang(lang) => {
                if let Some(editor) = self.editor() {
                    editor.set_lang(lang);
                }
            }
            Action::SetEol(eol) => {
                if let Some(editor) = self.editor() {
                    editor.buffer.set_eol(eol);
                }
            }
            Action::SetEncoding(encoding, bom) => {
                if let Some(editor) = self.editor() {
                    editor.buffer.set_encoding(encoding, bom);
                }
            }
            Action::ReadAs(encoding) => self.read_as(encoding),
            Action::SetIndent(indent) => {
                if let Some(editor) = self.editor() {
                    editor.buffer.set_indent(indent);
                }
            }
            Action::SetTabWidth(width) => self.set_tab_width(width),
            Action::Sheet(sheet) => {
                if let Some(id) = self.tab().map(|t| t.id) {
                    self.load_sheet(id, sheet);
                }
            }
            Action::ScrollSheets(direction) => {
                if let Some(View::Grid(grid)) = self.tab_mut().map(|t| &mut t.view) {
                    grid.scroll_sheets(direction);
                }
            }
            Action::OpenDiffFile => {
                if let Some(path) = self.tab().and_then(|t| t.path.clone()) {
                    self.open(&path, None);
                }
            }
            _ => {}
        }
    }

    fn sidebar_row(&mut self, row: usize) {
        match self.sidebar.mode {
            SidebarMode::Files => {
                if let Some(path) = self.sidebar.click_file(row) {
                    self.remember_place();
                    self.open(&path, None);
                }
            }
            SidebarMode::Search => {
                if let Some((path, line, range)) = self.sidebar.click_match(row) {
                    self.remember_place();
                    self.open(&path, Some((line, Spot::Bytes(range))));
                }
            }
            SidebarMode::Changes => {
                let change = self.status.as_ref().and_then(|s| s.changes.get(row)).cloned();

                if let Some(change) = change {
                    self.show_diff(&change.path, Some(change.old));
                }
            }
        }
    }

    pub fn mouse_up(&mut self, x: i32, y: i32) {
        let Some(drag) = self.drag.take() else {
            let action = self.hit_at(x, y).map(|h| h.action.clone());

            match action {
                Some(Action::Minimize) => self.window.minimize(),
                Some(Action::Maximize) => self.window.toggle_maximize(),
                Some(Action::Close) => self.try_quit(),
                _ => {}
            }

            return;
        };

        if let Drag::View = drag {
            match self.tab_mut().map(|t| &mut t.view) {
                Some(View::Editor(editor)) => {
                    editor.mouse_up();

                    if editor.buffer.sels().len() == MAX_CARETS {
                        self.say(&format!("Only {MAX_CARETS} rows are selected."));
                    }
                }
                Some(View::Doc(doc)) => doc.mouse_up(),
                Some(View::Grid(grid)) => grid.mouse_up(),
                _ => {}
            }
        }

        self.redraw();
    }

    /// The middle button closes a tab.
    pub fn middle_click(&mut self, x: i32, y: i32) {
        if let Some(Action::SelectTab(index) | Action::CloseTab(index)) =
            self.hit_at(x, y).map(|h| h.action.clone())
        {
            self.close_tab(index);
        }
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    fn scroll(&mut self, id: ScrollId) -> Option<&mut Scroll> {
        match id {
            ScrollId::View => self.tab_mut()?.scroll(),
            ScrollId::Sidebar => Some(&mut self.sidebar.scroll),
            ScrollId::Palette => self.palette.as_mut().map(|p| &mut p.scroll),
        }
    }

    fn is_over_sidebar(&self, x: i32) -> bool {
        self.settings.sidebar && x < self.ui.px(self.sidebar.width)
    }

    /// `lines` is in wheel lines; `smooth` is false for touch pads, which send small steps themselves.
    pub fn wheel(&mut self, dx: f64, dy: f64, mods: Mods, smooth: bool) {
        if mods.ctrl && self.palette.is_none() {
            self.zoom(self.ui.code_size - dy.signum() as f32);
            self.redraw();
            return;
        }

        let (x, y) = self.ui.mouse;
        let step = self.ui.row_height() as f64;
        let (dx, dy) = if mods.shift { (dy, 0.0) } else { (dx, dy) };

        if y < self.title_height() && self.palette.is_none() {
            self.tab_scroll += ((dx + dy) * 30.0) as i32;
            self.redraw();
            return;
        }

        self.menu = None;
        let over_sidebar = self.is_over_sidebar(x);
        let id = if self.palette.is_some() {
            ScrollId::Palette
        } else if over_sidebar {
            ScrollId::Sidebar
        } else {
            ScrollId::View
        };

        if let Some(scroll) = self.scroll(id) {
            scroll.wheel(dx * step, dy * step, smooth);
        }

        self.redraw();
    }

    // ---- Drawing

    pub fn title_height(&self) -> i32 {
        self.ui.px(38.0)
    }

    pub fn resize(&mut self, width: i32, height: i32) {
        self.ui.canvas.resize(width, height);
        self.redraw();
    }

    pub fn set_scale(&mut self, scale: f32) {
        self.ui.scale = scale;
        // All text has another size now.
        self.zoom(self.ui.code_size);
        self.redraw();
    }

    /// Draws everything inside `clip`, band by band. `show` gets each band with its pixels.
    pub fn render(&mut self, clip: Rect, mut show: impl FnMut(Rect, &[u32])) {
        const ROWS: i32 = 128;
        self.ui.now = Instant::now();
        // Without pixels first: it moves the scroll positions, so that all bands see the same ones.
        self.ui.canvas.set_band(0, 0);
        self.draw(Rect::default());

        for y in (clip.y..clip.bottom()).step_by(ROWS as usize) {
            self.ui.canvas.set_band(y, ROWS.min(clip.bottom() - y));
            self.draw(clip);
            show(self.ui.canvas.band(), self.ui.canvas.pixels());
        }
    }

    fn draw(&mut self, clip: Rect) {
        self.update_hunks();
        let bounds = self.ui.canvas.bounds();
        self.ui.canvas.set_clip(clip);
        self.ui.hits.clear();
        self.ui.animating = false;
        self.ui.tip = None;
        self.ui.hover = self.palette.is_none() && self.modal.is_none() && self.menu.is_none();
        let mut area = bounds;
        let title = area.cut_top(self.title_height());
        let status = area.cut_bottom(self.ui.px(26.0));

        if self.settings.sidebar {
            let side = area.cut_left(self.ui.px(self.sidebar.width).min(bounds.w * 2 / 3));
            self.draw_sidebar(side);
        }

        self.draw_view(area);
        self.draw_status(status);
        self.draw_title(title);

        if let Some(mut bar) = self.find.take() {
            bar.draw(self, area);
            self.find = Some(bar);
        }

        self.draw_toast(area);

        if self.tip_on {
            self.draw_tip(bounds);
        }

        if let Some(menu) = &self.menu {
            self.ui.hover = true;
            self.ui.hits.push(crate::ui::Hit {
                rect: bounds,
                action: Action::CloseMenu,
                cursor: Cursor::Arrow,
            });
            menu.draw(&mut self.ui, bounds);
        }

        if let Some(mut palette) = self.palette.take() {
            self.ui.hover = self.modal.is_none();
            self.ui.hits.push(crate::ui::Hit {
                rect: bounds,
                action: Action::ClosePalette,
                cursor: Cursor::Arrow,
            });
            palette.draw(&mut self.ui, bounds);
            self.palette = Some(palette);
        }

        if let Some(modal) = self.modal.take() {
            self.ui.hover = true;
            self.ui.hits.push(crate::ui::Hit {
                rect: bounds,
                action: Action::Nothing,
                cursor: Cursor::Arrow,
            });
            modal.draw(&mut self.ui, bounds);
            self.modal = Some(modal);
        }
    }

    fn draw_view(&mut self, area: Rect) {
        let focused = self.focus == Focus::View && self.palette.is_none() && self.modal.is_none();
        let pattern = self.find.as_ref().and_then(|f| f.pattern.clone());
        let ui = &mut self.ui;
        let old = ui.canvas.push_clip(area);
        ui.canvas.fill(area, ui.theme.editor);

        match self.tabs.get_mut(self.active).map(|t| &mut t.view) {
            Some(View::Editor(editor)) => {
                editor.update_found(pattern.as_ref());
                editor.draw(ui, area, focused);
            }
            Some(View::Grid(grid)) => grid.draw(ui, area, focused),
            Some(View::Doc(doc)) => doc.draw(ui, area),
            Some(View::Diff(diff)) => diff.draw(ui, area),
            Some(View::Message(text)) => {
                let font = ui.font();
                let color = ui.theme.muted;
                let row = Rect::new(
                    area.x + ui.px(24.0),
                    area.y + area.h / 2 - ui.px(20.0),
                    area.w - ui.px(48.0),
                    ui.px(24.0),
                );
                ui.label_centered(font, row, &text.clone(), color);
            }
            Some(View::Waiting | View::Loading) => {}
            None => {
                let recent = self.recent_folders();
                crate::ui::chrome::draw_welcome(&mut self.ui, area, &recent);
            }
        }

        self.ui.canvas.set_clip(old);
    }
}

fn editor_key(ui: &mut Ui, editor: &mut Editor, key: VIRTUAL_KEY, mods: Mods) -> bool {
    let shift = mods.shift;

    if mods.alt {
        return false;
    }

    match (key, mods.ctrl) {
        (VK_LEFT, false) => editor.motion(Motion::Left, shift),
        (VK_RIGHT, false) => editor.motion(Motion::Right, shift),
        (VK_LEFT, true) => editor.motion(Motion::WordLeft, shift),
        (VK_RIGHT, true) => editor.motion(Motion::WordRight, shift),
        (VK_HOME, false) => editor.motion(Motion::LineStart, shift),
        (VK_END, false) => editor.motion(Motion::LineEnd, shift),
        (VK_HOME, true) => editor.motion(Motion::Start, shift),
        (VK_END, true) => editor.motion(Motion::End, shift),
        (VK_UP, false) => editor.move_vertical(ui, Vertical::Up, shift),
        (VK_DOWN, false) => editor.move_vertical(ui, Vertical::Down, shift),
        (VK_UP | VK_DOWN, true) => {
            let step = ui.row_height() as f64;
            editor
                .scroll
                .wheel(0.0, if key == VK_UP { -step } else { step }, false);
        }
        (VK_PRIOR, false) => editor.move_vertical(ui, Vertical::PageUp, shift),
        (VK_NEXT, false) => editor.move_vertical(ui, Vertical::PageDown, shift),
        (VK_BACK, ctrl) => {
            editor
                .buffer
                .delete(if ctrl { Motion::WordLeft } else { Motion::Left });
            editor.reveal_caret();
        }
        (VK_DELETE, ctrl) => {
            editor
                .buffer
                .delete(if ctrl { Motion::WordRight } else { Motion::Right });
            editor.reveal_caret();
        }
        (VK_RETURN, ctrl) => {
            match (ctrl, shift) {
                (true, false) => editor.buffer.insert_line_below(),
                (true, true) => editor.buffer.insert_line_above(),
                _ => editor.buffer.newline(),
            }

            editor.reveal_caret();
        }
        (VK_TAB, false) => {
            if shift {
                editor.buffer.outdent();
            } else {
                editor.buffer.tab();
            }

            editor.reveal_caret();
        }
        _ => return false,
    }

    true
}

fn grid_key(grid: &mut Grid, key: VIRTUAL_KEY, mods: Mods) -> bool {
    let motion = match (key, mods.ctrl) {
        (VK_LEFT, false) => GridMove::Left,
        (VK_RIGHT, false) => GridMove::Right,
        (VK_UP, false) => GridMove::Up,
        (VK_DOWN, false) => GridMove::Down,
        (VK_LEFT, true) | (VK_HOME, false) => GridMove::RowStart,
        (VK_RIGHT, true) | (VK_END, false) => GridMove::RowEnd,
        (VK_UP, true) | (VK_HOME, true) => GridMove::First,
        (VK_DOWN, true) | (VK_END, true) => GridMove::Last,
        (VK_PRIOR, false) => GridMove::PageUp,
        (VK_NEXT, false) => GridMove::PageDown,
        (VK_RETURN, _) => {
            grid.enter(mods.shift);
            return true;
        }
        (VK_TAB, false) => {
            if !grid.accept_edit() {
                return true;
            }

            grid.step(
                if mods.shift {
                    GridMove::Left
                } else {
                    GridMove::Right
                },
                false,
            );
            return true;
        }
        (VK_F2, _) => {
            grid.start_edit(None);
            return true;
        }
        (VK_DELETE, _) => {
            grid.clear_cells();
            return true;
        }
        _ => return false,
    };

    if grid.accept_edit() {
        grid.step(motion, mods.shift);
    }

    true
}

pub fn file_title(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}
