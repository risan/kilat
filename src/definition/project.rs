//! What one lookup may ask the disk. The paths come from the text of a project, so they must not
//! lead out of it, also not through a link, and they must not make work without end.

use crate::files::wsl_path;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::fs::Metadata;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// So many files and folders may one lookup ask about. A real one needs some hundreds.
const MAX_PROBES: usize = 10_000;

/// Maps of big PHP projects have some megabytes.
const MAX_CONFIG: u64 = 16 << 20;

/// Files that make a folder a project of its own.
const MANIFESTS: [&str; 6] = [
    "package.json",
    "tsconfig.json",
    "composer.json",
    "go.mod",
    "Cargo.toml",
    "pyproject.toml",
];

pub struct Project<'a> {
    /// The dependencies are in here too: `node_modules`, `vendor` and `.venv`.
    pub root: PathBuf,
    /// The root with its links followed, asked for the first link; None when the drive cannot tell.
    real: OnceCell<Option<PathBuf>>,
    left: Cell<usize>,
    /// Whether each folder that was on the way to a path is part of the project.
    folders: RefCell<HashMap<PathBuf, bool>>,
    cancel: &'a AtomicBool,
}

impl<'a> Project<'a> {
    /// The open folder when it holds `file`, else the nearest folder above it with a manifest, else
    /// its own folder.
    pub fn new(open: Option<&Path>, file: &Path, cancel: &'a AtomicBool) -> Self {
        let file = normalize(file);
        let own = || {
            let folders = file.ancestors().skip(1).take(30);
            let mut folders = folders.filter(|folder| !folder.as_os_str().is_empty());
            let nearest = folders.clone().next();
            folders
                .find(|folder| MANIFESTS.iter().any(|name| folder.join(name).is_file()))
                .or(nearest)
        };
        let open = open.map(normalize);
        let root = open
            .filter(|open| file.as_os_str().is_empty() || file.starts_with(open))
            .or_else(|| own().map(Path::to_owned))
            .unwrap_or_default();

        Self {
            real: OnceCell::new(),
            root,
            left: Cell::new(MAX_PROBES),
            folders: RefCell::default(),
            cancel,
        }
    }

    /// False after a cancel, and when the lookup has asked enough.
    pub fn can_ask(&self) -> bool {
        self.left.get() > 0 && !self.cancel.load(Ordering::Relaxed)
    }

    /// `path` without `.` and `..`, when it is something inside the project.
    fn find(&self, path: &Path) -> Option<(PathBuf, Metadata)> {
        if !self.can_ask() || self.root.as_os_str().is_empty() {
            return None;
        }

        self.left.set(self.left.get() - 1);
        let path = normalize(path);

        // Before the disk is asked at all.
        if !path.starts_with(&self.root) {
            return None;
        }

        let info = self.look(&path)?;
        Some((path, info))
    }

    /// What is at `path`, which starts with the root, when no link on the way leads out of the
    /// project. Only links are followed to their end: that takes several round trips in WSL.
    fn look(&self, path: &Path) -> Option<Metadata> {
        if path == self.root {
            return std::fs::metadata(path).ok();
        }

        let folder = path.parent()?;
        let known = self.folders.borrow().get(folder).copied();
        let inside = known.unwrap_or_else(|| {
            let inside = folder == self.root || self.look(folder).is_some();
            self.folders.borrow_mut().insert(folder.to_owned(), inside);
            inside
        });

        if !inside {
            return None;
        }

        let info = std::fs::symlink_metadata(path).ok()?;

        if !info.is_symlink() {
            return Some(info);
        }

        // A drive that cannot tell where its links lead gets none of them followed.
        let root = self.real.get_or_init(|| std::fs::canonicalize(&self.root).ok());
        let real = std::fs::canonicalize(path).ok()?;
        real.starts_with(root.as_ref()?)
            .then(|| std::fs::metadata(path).ok())
            .flatten()
    }

    /// The path without `.` and `..`, when it is a file of the project.
    pub fn file(&self, path: &Path) -> Option<PathBuf> {
        let (path, info) = self.find(path)?;
        info.is_file().then_some(path)
    }

    /// The file or folder of a Rust or Python module. `names` has the parts that the code spells, and
    /// `Store` is never the module `store`, also on a disk of Windows, where both lead to one file.
    pub fn module(&self, folder: &Path, names: &Path) -> Option<PathBuf> {
        let (path, _) = self.find(&folder.join(names))?;

        has_names(folder, names).then_some(path)
    }

    pub fn is_file(&self, path: &Path) -> bool {
        self.file(path).is_some()
    }

    pub fn is_dir(&self, path: &Path) -> bool {
        self.find(path).is_some_and(|(_, info)| info.is_dir())
    }

    /// A configuration file.
    pub fn read_text(&self, path: &Path) -> Option<String> {
        let (path, info) = self.find(path)?;
        (info.is_file() && info.len() <= MAX_CONFIG)
            .then(|| std::fs::read_to_string(path).ok())
            .flatten()
    }

    /// The folders of the project from the one of `file` up to the root.
    pub fn folders(&self, file: &Path) -> impl Iterator<Item = PathBuf> {
        let file = normalize(file);
        let folders = file.ancestors().skip(1).map(Path::to_owned);
        let inside: Vec<_> = folders
            .take_while(|folder| !self.root.as_os_str().is_empty() && folder.starts_with(&self.root))
            .take(30)
            .collect();
        inside.into_iter()
    }
}

/// Whether the disk has the names in the same upper and lower case.
fn has_names(folder: &Path, names: &Path) -> bool {
    // There a wrong name finds nothing at all.
    if cfg!(not(windows)) || wsl_path(folder).is_some() {
        return true;
    }

    let mut folder = folder.to_owned();

    names.components().all(|name| {
        let is_there = std::fs::read_dir(&folder)
            .is_ok_and(|entries| entries.flatten().any(|e| e.file_name() == name.as_os_str()));
        folder.push(name);

        is_there
    })
}

/// Takes `.` and `..` out of a path without asking the disk.
pub fn normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();

    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            _ => result.push(part),
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_module_has_the_case_of_the_disk() {
        let dir = std::env::temp_dir().join(format!("kilat-module-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src/store")).unwrap();
        std::fs::write(dir.join("src/store/mod.rs"), "").unwrap();
        let cancel = AtomicBool::new(false);
        let project = Project::new(Some(&dir), &dir.join("src/main.rs"), &cancel);
        let has = |folder: &str, names: &str| project.module(&dir.join(folder), Path::new(names)).is_some();

        assert!(has("src", "store/mod.rs") && has("src", "store"));
        assert!(!has("src", "Store/mod.rs") && !has("src", "Store") && !has("src/store", "Mod.rs"));
        // The folder around it is not a name in the code.
        assert_eq!(has("SRC", "store/mod.rs"), cfg!(windows));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
