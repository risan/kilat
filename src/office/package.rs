//! The zip container of .xlsx and .docx files: parts and the relationships between them.

use super::file::SharedFile;
use super::xml::{self, Tree};
use anyhow::{Context, Result, anyhow};
use std::collections::HashMap;
use std::io::{self, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use zip::ZipArchive;
use zip::read::ZipFile;

/// Of the relationships of one part. Each target takes the folder of the part in front of it, so a
/// small file can ask for far more memory than its own size.
const MAX_RELATION_BYTES: usize = 16 << 20;

pub struct Package {
    archive: ZipArchive<SharedFile>,
    /// Of the whole file.
    size: u64,
    incomplete: AtomicBool,
}

pub struct Relation {
    /// The last segment of the relationship type, such as `worksheet`.
    pub kind: String,
    /// Full name of the part, or the address when `external`.
    pub target: String,
    pub external: bool,
}

pub type Relations = HashMap<String, Relation>;

pub type PartReader<'a> = BufReader<Budget<ZipFile<'a, SharedFile>>>;

/// Stops a zip bomb: a part may not unpack to much more than its packed size.
pub struct Budget<R> {
    inner: R,
    left: u64,
}

impl<R: Read> Read for Budget<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        self.left = self
            .left
            .checked_sub(read as u64)
            .ok_or_else(|| io::Error::other("a part of the file unpacks to a suspicious size"))?;

        Ok(read)
    }
}

impl Package {
    pub fn open(file: SharedFile) -> Result<Package> {
        let size = file.len();
        let archive = ZipArchive::new(file).context("the file is damaged or incomplete")?;

        Ok(Package {
            archive,
            size,
            incomplete: AtomicBool::new(false),
        })
    }

    /// Notes that something of the file is not shown.
    pub fn mark_incomplete(&self) {
        self.incomplete.store(true, Ordering::Relaxed);
    }

    pub fn is_incomplete(&self) -> bool {
        self.incomplete.load(Ordering::Relaxed)
    }

    /// The number of a part in the zip, which is the same however its name is written.
    pub fn index(&self, part: &str) -> Option<usize> {
        let part = part.trim_start_matches('/');
        self.archive.index_for_name_raw(part.as_bytes()).or_else(|| {
            // Some programs write other letter cases, or backslashes.
            let plain = |byte: &u8| {
                if *byte == b'\\' {
                    b'/'
                } else {
                    byte.to_ascii_lowercase()
                }
            };
            let mut names = self.archive.file_names_raw();
            names.position(|name| name.iter().map(plain).eq(part.as_bytes().iter().map(plain)))
        })
    }

    pub fn has(&self, part: &str) -> bool {
        self.index(part).is_some()
    }

    /// A wrong checksum is an error at the end of the part, after all of its content was read.
    pub fn read<T>(&self, part: &str, read: impl FnOnce(PartReader) -> Result<T>) -> Result<T> {
        let index = self
            .index(part)
            .ok_or_else(|| anyhow!("the file has no part {part:?}"))?;
        let mut archive = self.archive.clone();
        let file = archive.by_index(index)?;
        // The packed size is only what the file says, and no part is larger than the file.
        let left = (64 << 20) + file.compressed_size().min(self.size).saturating_mul(100);

        read(BufReader::with_capacity(64 << 10, Budget { inner: file, left }))
    }

    /// The content of a part of at most `limit` bytes, or None for a larger one. Of a damaged part
    /// it returns what can be read.
    pub fn bytes(&self, part: &str, limit: usize) -> Result<Option<Vec<u8>>> {
        self.read(part, |input| {
            let mut bytes = Vec::new();
            let result = input.take(limit as u64 + 1).read_to_end(&mut bytes);
            if result.is_err() || bytes.len() > limit {
                self.mark_incomplete();
            }

            Ok(Some(bytes).filter(|bytes| bytes.len() <= limit))
        })
    }

    /// Of a damaged part the tree holds what can be read.
    pub fn tree(&self, part: &str) -> Result<Tree> {
        let mut tree = Tree::default();
        let result = self.read(part, |input| tree.fill(&mut xml::reader(input), None));
        if tree.cut || (result.is_err() && self.has(part)) {
            self.mark_incomplete();
        }

        if tree.root().is_none() {
            result?;
        }

        Ok(tree)
    }

    /// The tree of a part that another one refers to, so it has to be there.
    pub fn related(&self, relations: &Relations, kind: &str) -> Option<Tree> {
        let tree = self.tree(first_of_kind(relations, kind)?);
        if tree.is_err() {
            self.mark_incomplete();
        }

        tree.ok()
    }

    /// The relationships of a part, by id. Empty when it has none. `""` is the package itself.
    pub fn relations(&self, part: &str) -> Relations {
        let (folder, name) = part.rsplit_once('/').unwrap_or(("", part));
        let path = resolve(folder, &format!("_rels/{name}.rels"));
        let mut relations = Relations::new();
        let Ok(tree) = self.tree(&path) else {
            return relations;
        };

        let Some(root) = tree.root() else {
            return relations;
        };

        let mut bytes_left = MAX_RELATION_BYTES;
        for node in root.children() {
            let (Some(id), Some(target)) = (node.attr("Id"), node.attr("Target")) else {
                continue;
            };

            // No part name or address is this long.
            if target.len() > usize::from(u16::MAX) {
                self.mark_incomplete();
                continue;
            }

            let external = node.attr("TargetMode") == Some("External");
            let kind = node.attr("Type").unwrap_or("").rsplit('/').next().unwrap_or("");
            let target = if external {
                target.to_string()
            } else {
                resolve(folder, target)
            };
            let Some(left) = bytes_left.checked_sub(id.len() + kind.len() + target.len()) else {
                self.mark_incomplete();
                break;
            };

            bytes_left = left;
            relations.insert(
                id.to_string(),
                Relation {
                    kind: kind.to_string(),
                    target,
                    external,
                },
            );
        }

        relations
    }

    /// The part that holds the workbook or the document.
    pub fn main_part(&self, fallback: &str) -> String {
        let relations = self.relations("");
        let main = relations
            .into_values()
            .find(|relation| relation.kind == "officeDocument");

        main.map_or_else(|| fallback.to_string(), |relation| relation.target)
    }
}

pub fn first_of_kind<'a>(relations: &'a Relations, kind: &str) -> Option<&'a str> {
    let mut of_kind = relations
        .values()
        .filter(|relation| relation.kind == kind && !relation.external);
    of_kind.next().map(|relation| relation.target.as_str())
}

fn resolve(folder: &str, target: &str) -> String {
    let target = target.replace('\\', "/");
    let mut path: Vec<&str> = Vec::new();
    if !target.starts_with('/') {
        path.extend(folder.split('/').filter(|segment| !segment.is_empty()));
    }

    for segment in target.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                path.pop();
            }
            _ => path.push(segment),
        }
    }

    path.join("/")
}
