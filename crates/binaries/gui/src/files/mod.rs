//! A session's scratch files: the opened folder or file, read when asked for.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_present::{ScratchOpen, ScratchShown};
use client_state::re_exports::{SessionId, TurnId};
use client_state::view::{IntentFailure, IntentId, Q, ScratchContents, ScratchKind};

use crate::ui::Viewed;

pub(crate) use text::FileText;
#[cfg(test)]
pub(crate) use text::NARROWEST;
pub(crate) use view::view;

mod text;
mod update;
mod view;

/// Bytes of a file read at first.
pub(crate) const FIRST: u64 = 256 * 1024;
/// Bytes of a file shown at most; the CLI writes out the whole of a larger one.
pub(crate) const MOST: u64 = 4 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(crate) enum FilesMsg {
    Open(Q<SessionId>, Place),
    /// Opens a path of the same session.
    Go(String, ScratchKind),
    /// Opens the folder that holds the opened path.
    Up,
    /// Reads the opened path again, also after a failure.
    Refresh,
    /// Reads the next part.
    More,
    Scrolled(Viewed),
    /// A file's text was laid out in rows.
    Laid(Arc<FileText>),
}

/// Where the files are opened from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Place {
    /// The scratch folder itself.
    Folder,
    /// A file that a plan names.
    Plan(String),
}

/// The opened folder or file; the files themselves live on the master.
#[derive(Debug)]
pub(crate) struct FilesPage {
    pub(crate) open: ScratchOpen,
    /// The read in flight.
    pub(crate) reading: Option<IntentId>,
    /// Why the last read failed; what was read before stays.
    pub(crate) failure: Option<IntentFailure>,
    pub(crate) text: Option<Arc<FileText>>,
    /// What is being laid out in rows.
    laying: Option<(Arc<ScratchContents>, usize)>,
    pub(crate) viewed: Viewed,
    /// Counts opened paths, so that each starts at its top.
    pub(crate) opened: u32,
    /// Whether a plan's button opened the shown file.
    pub(crate) from_plan: bool,
    /// Changes when a script ends.
    ended: Option<(TurnId, usize)>,
    /// A script ended while a read was under way.
    outdated: bool,
}

impl FilesPage {
    pub(crate) fn new(session: Q<SessionId>, place: Place) -> Self {
        let (path, from_plan) = match place {
            Place::Folder => (String::new(), false),
            Place::Plan(path) => (path, true),
        };
        Self {
            open: ScratchOpen::new(session, path, ScratchKind::File, 1, FIRST),
            reading: None,
            failure: None,
            text: None,
            laying: None,
            viewed: Viewed::default(),
            opened: 0,
            from_plan,
            ended: None,
            outdated: false,
        }
    }

    /// What the last layout task works on.
    #[cfg(test)]
    pub(crate) fn laying(&self) -> Option<(Arc<ScratchContents>, usize)> {
        self.laying.clone()
    }

    /// Makes the next snapshot look as if a script had ended.
    #[cfg(test)]
    pub(crate) fn forget_scripts(&mut self) {
        if let Some((_, ended)) = &mut self.ended {
            *ended += 1;
        }
    }

    /// The shown file.
    pub(crate) fn contents(&self) -> Option<&Arc<ScratchContents>> {
        match self.open.shown() {
            Some(ScratchShown::File(contents)) => Some(contents),
            Some(ScratchShown::Folder(_)) | None => None,
        }
    }

    /// Whether another part can be read into this page.
    pub(crate) fn has_more(&self) -> bool {
        match self.open.shown() {
            Some(ScratchShown::Folder(folder)) => folder.has_more(),
            Some(ScratchShown::File(contents)) => {
                contents.is_cut() && held(contents) < MOST && is_text(self.text.as_deref())
            }
            None => false,
        }
    }
}

/// Bytes of a file that were read.
pub(crate) fn held(contents: &ScratchContents) -> u64 {
    u64::try_from(contents.data().len()).unwrap_or(u64::MAX)
}

fn is_text(text: Option<&FileText>) -> bool {
    text.is_some_and(|text| !text.is_binary())
}
