//! Folder trees: flat on the wire, so that decoding one is bounded by its entries.
use crate::prelude::*;

use serde::{Deserialize, Deserializer, Serialize};

use super::{MAX_FILE_PATH_BYTES, MAX_TREE_ENTRIES};

/// The type of an entry, or of what a link leads to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum FileKind {
    File,
    Folder,
    /// A link that was not followed or leads nowhere.
    Symlink,
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TreeEntry {
    /// Without a separator.
    pub name: String,
    pub kind: FileKind,
    pub is_link: bool,
}

/// One entered folder, before the tree is built.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TreeFolder {
    /// `/`-separated and relative to the scanned folder; empty for that folder.
    pub path: String,
    pub entries: Vec<TreeEntry>,
}

/// A listed tree. Each parent path is held once.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct FileTree {
    #[serde(deserialize_with = "folders")]
    folders: Vec<Span>,
    /// The entries of all folders, in the folders' order.
    #[serde(deserialize_with = "entries")]
    entries: Vec<TreeEntry>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Span {
    path: String,
    entries: u32,
}

impl FileTree {
    /// Builds a tree from its folders, the scanned one first.
    ///
    /// # Errors
    /// [`ErrorKind::TooLarge`] above [`MAX_TREE_ENTRIES`], [`ErrorKind::InvalidEncoding`] for a
    /// name or folder path that could leave the scanned folder.
    /// # Panics
    /// Does not panic.
    pub fn try_new(folders: impl IntoIterator<Item = TreeFolder>) -> Result<Self, Error> {
        let mut tree = Self::default();
        for folder in folders {
            if folder.entries.len() > MAX_TREE_ENTRIES.saturating_sub(tree.entries.len()) {
                return Err(frame_err!(TooLarge, "a listing has too many entries"));
            }
            let entries = u32::try_from(folder.entries.len())
                .map_err(|source| frame_err!(TooLarge, "a folder is too large", source))?;
            tree.folders.push(Span {
                path: folder.path,
                entries,
            });
            tree.entries.extend(folder.entries);
        }
        tree.validate()?;
        Ok(tree)
    }

    /// Returns each folder's path with its entries.
    pub fn folders(&self) -> impl Iterator<Item = (&str, &[TreeEntry])> {
        let mut rest = self.entries.as_slice();
        self.folders.iter().map(move |folder| {
            let count = (folder.entries as usize).min(rest.len());
            let (entries, after) = rest.split_at(count);
            rest = after;
            (folder.path.as_str(), entries)
        })
    }

    /// Returns the number of entries in all folders.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns whether no folder has an entry.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(super) fn validate(&self) -> Result<(), Error> {
        // Every folder below the first is itself an entry.
        if self.entries.len() > MAX_TREE_ENTRIES || self.folders.len() > self.entries.len() + 1 {
            return Err(frame_err!(TooLarge, "a listing has too many entries"));
        }
        let spanned: u64 = self
            .folders
            .iter()
            .map(|folder| u64::from(folder.entries))
            .sum();
        if spanned != self.entries.len() as u64 {
            return Err(frame_err!(InvalidEncoding, "invalid listing"));
        }
        self.folders
            .iter()
            .try_for_each(|folder| validate_folder(&folder.path))?;
        self.entries
            .iter()
            .try_for_each(|entry| validate_name(&entry.name))
    }
}

fn validate_folder(path: &str) -> Result<(), Error> {
    if path.len() > MAX_FILE_PATH_BYTES {
        return Err(frame_err!(TooLarge, "a listed folder's path is too long"));
    }
    if path.is_empty() {
        return Ok(());
    }
    path.split('/').try_for_each(validate_name)
}

pub(super) fn validate_name(name: &str) -> Result<(), Error> {
    if matches!(name, "" | "." | "..") || name.contains(['/', '\0']) {
        return Err(frame_err!(InvalidEncoding, "invalid name in a listing"));
    }
    Ok(())
}

/// Reads at most [`MAX_TREE_ENTRIES`] items.
pub(super) fn entries<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    crate::codec::limited_vec(deserializer, MAX_TREE_ENTRIES)
}

/// Reads at most one folder more than there may be entries.
fn folders<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Span>, D::Error> {
    crate::codec::limited_vec(deserializer, MAX_TREE_ENTRIES + 1)
}
