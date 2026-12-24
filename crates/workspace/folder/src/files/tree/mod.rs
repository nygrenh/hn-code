//! Complete listings of a folder tree.
use crate::prelude::*;

use super::{EntryKind, Links, confined::Confined};
use crate::OperationControl;
use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Entries read between two checks of the deadline and cancellation.
const CHECK_EVERY: usize = 1024;

/// Bounds and options of one tree listing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TreeLimits {
    max_entries: usize,
    max_depth: Option<u32>,
    links: Links,
}

impl TreeLimits {
    /// Lists every level and keeps links as entries.
    pub const fn new(max_entries: usize) -> Self {
        Self {
            max_entries,
            max_depth: None,
            links: Links::Keep,
        }
    }

    /// Lists only `levels` levels, one for the folder's own entries; zero counts as one.
    #[must_use]
    pub const fn with_max_depth(mut self, levels: Option<u32>) -> Self {
        self.max_depth = levels;
        self
    }

    /// Enters linked folders too with [`Links::Follow`].
    #[must_use]
    pub const fn with_links(mut self, links: Links) -> Self {
        self.links = links;
        self
    }
}

/// A listed tree, grouped by folder so that each parent path is held once.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Tree {
    /// The folders that were entered, the scanned one first and parents before children.
    pub folders: Vec<TreeFolder>,
}

/// One entered folder of a [`Tree`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TreeFolder {
    /// Relative to the scanned folder; empty for that folder.
    pub path: PathBuf,
    /// Its entries in name order.
    pub entries: Vec<TreeEntry>,
}

/// One entry of a [`TreeFolder`].
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct TreeEntry {
    /// The name.
    pub name: OsString,
    /// The type, of the target when the entry is a link that leads somewhere in the folder.
    pub kind: EntryKind,
    /// Whether the entry itself is a symbolic link.
    pub is_link: bool,
}

/// A folder still to be listed.
struct Pending {
    real: PathBuf,
    path: PathBuf,
    depth: u32,
    /// The folders whose links led here, against cycles.
    through: Option<Arc<Through>>,
}

/// A folder that a followed link lies in, and the one before it.
struct Through {
    folder: PathBuf,
    before: Option<Arc<Self>>,
}

impl Pending {
    /// Whether entering `target` from here would come back to a folder above.
    fn is_inside(&self, target: &Path) -> bool {
        let before = std::iter::successors(self.through.as_deref(), |link| link.before.as_deref());
        self.real.starts_with(target)
            || before
                .into_iter()
                .any(|link| link.folder.starts_with(target))
    }
}

/// Lists what is below the real folder `start`.
pub(super) fn scan(
    root: &Confined,
    start: PathBuf,
    limits: TreeLimits,
    control: &OperationControl,
) -> Result<Tree, Error> {
    let mut tree = Tree::default();
    let mut left = limits.max_entries;
    let mut pending = vec![Pending {
        real: start,
        path: PathBuf::new(),
        depth: 1,
        through: None,
    }];
    while let Some(folder) = pending.pop() {
        control.check()?;
        let listed = match fs::read_dir(&folder.real) {
            Ok(listed) => listed,
            // As in Python, a folder below that is gone or closed to us is not entered.
            Err(error) if folder.depth > 1 && is_unreadable(&error) => continue,
            Err(error) => return Err(root.error(error)),
        };
        let mut entries = Vec::new();
        for (index, entry) in listed.enumerate() {
            if index % CHECK_EVERY == CHECK_EVERY - 1 {
                control.check()?;
            }
            let entry = entry.map_err(|error| root.error(error))?;
            let name = entry.file_name();
            if root.leaves_out(&name, &folder.real.join(&name)) {
                continue;
            }
            left = left.checked_sub(1).ok_or_else(|| {
                let limit = limits.max_entries as u64;
                folder_err!(TooLarge { limit }, format!("more than {limit} entries"))
            })?;
            entries.push(describe(root, &folder.real, name, &entry));
        }
        entries.sort_unstable();
        if limits.max_depth.is_none_or(|levels| folder.depth < levels) {
            let below = entries.iter().rev().filter_map(|entry| {
                (entry.kind == EntryKind::Directory)
                    .then(|| enter(root, &folder, entry, limits.links))
                    .flatten()
            });
            // Reversed, so that the stack pops them in name order.
            pending.extend(below);
        }
        tree.folders.push(TreeFolder {
            path: folder.path,
            entries,
        });
    }
    Ok(tree)
}

fn describe(root: &Confined, parent: &Path, name: OsString, entry: &fs::DirEntry) -> TreeEntry {
    let own = entry.file_type().map_or(EntryKind::Other, EntryKind::from);
    let is_link = own == EntryKind::Symlink;
    // A link that leads out of the folder or nowhere says nothing about its target.
    let target = is_link
        .then(|| root.follow(&parent.join(&name)).ok())
        .flatten()
        .and_then(|real| fs::metadata(real).ok());
    TreeEntry {
        name,
        kind: target.map_or(own, |metadata| EntryKind::from(&metadata)),
        is_link,
    }
}

/// The folder `entry` of `parent`, unless it is a link that is kept or leads back up.
fn enter(root: &Confined, parent: &Pending, entry: &TreeEntry, links: Links) -> Option<Pending> {
    let real = parent.real.join(&entry.name);
    let (real, through) = if entry.is_link {
        let target = root
            .follow(&real)
            .ok()
            .filter(|target| links == Links::Follow && !parent.is_inside(target))?;
        let link = Through {
            folder: parent.real.clone(),
            before: parent.through.clone(),
        };
        (target, Some(Arc::new(link)))
    } else {
        (real, parent.through.clone())
    };
    Some(Pending {
        real,
        path: parent.path.join(&entry.name),
        depth: parent.depth.saturating_add(1),
        through,
    })
}

fn is_unreadable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory | io::ErrorKind::PermissionDenied
    )
}
