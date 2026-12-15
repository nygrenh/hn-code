//! The folder browser dialog: pick a project folder on the master's computer.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::FolderProblem;

pub(crate) use read::{Entry, Listing, Picked, Repo, basename, check_here, shorten};
pub(crate) use view::{body, view};

mod read;
mod update;
mod view;

/// Who asked for a folder.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FolderTarget {
    /// First-run Setup.
    Setup,
    /// The new-session screen.
    NewSession,
}

#[derive(Clone, Debug)]
pub(crate) enum FolderMsg {
    /// The path field changed.
    Path(String),
    /// Goes to the parent folder.
    Up,
    /// A folder row was pressed.
    Row(String),
    /// A listing arrived; stale ones are ignored.
    Listed(u64, Result<Listing, FolderProblem>),
    /// Takes the chosen folder.
    Confirm,
}

/// What the dialog shows of the folder it lists.
#[derive(Clone, Debug)]
pub(crate) enum Shown {
    Loading,
    Listed(Listing),
    Failed(FolderProblem),
}

/// The folder dialog and the folder it would take.
#[derive(Debug)]
pub(crate) struct FolderPicker {
    pub(crate) target: FolderTarget,
    /// Whether this computer is the master's, so its folders can be read.
    pub(crate) local: bool,
    pub(crate) path: String,
    pub(crate) shown: Shown,
    /// A repository row picked in the listing.
    pub(crate) selected: Option<String>,
    /// The read in flight, by number.
    asked: u64,
}

impl FolderPicker {
    pub(crate) fn new(target: FolderTarget, local: bool, start: String) -> Self {
        Self {
            target,
            local,
            path: start,
            shown: Shown::Loading,
            selected: None,
            asked: 0,
        }
    }

    /// The folder the primary action takes, as shown in the listing.
    pub(crate) fn chosen(&self) -> Option<Picked> {
        let Shown::Listed(listing) = &self.shown else {
            return None;
        };
        if let Some(entry) = self
            .selected
            .as_ref()
            .and_then(|path| listing.entries.iter().find(|entry| &entry.path == path))
        {
            return Some(self.picked(&entry.path, entry.repo.as_ref()));
        }
        listing
            .repo
            .as_ref()
            .map(|repo| self.picked(&listing.path, Some(repo)))
    }

    fn picked(&self, path: &str, repo: Option<&Repo>) -> Picked {
        Picked {
            path: read::expand(path).display().to_string(),
            name: basename(path),
            head: repo.and_then(|repo| repo.head.clone()),
        }
    }

    /// Why nothing can be taken yet.
    pub(crate) fn blocked(&self) -> Option<FolderProblem> {
        if !self.local {
            return (!read::absolute(&self.path)).then_some(FolderProblem::Relative);
        }
        match &self.shown {
            Shown::Loading => Some(FolderProblem::Empty),
            Shown::Failed(problem) => Some(problem.clone()),
            Shown::Listed(_) if self.chosen().is_some() => None,
            Shown::Listed(listing) => Some(match &listing.top {
                Some(top) => FolderProblem::InsideRepository { top: top.clone() },
                None => FolderProblem::NotRepository,
            }),
        }
    }
}
