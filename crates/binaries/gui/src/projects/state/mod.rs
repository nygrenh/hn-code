//! Catalog UI state and its messages.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use client_state::re_exports::{MasterId, ProjectId, SessionId, TurnId};
use client_state::view::{IntentId, Q, SessionRow, TurnOverrides};
use iced::widget::text_editor;

use super::dialog::{Dialog, DialogMsg};
use super::offers::{ModeChoice, Offers, ProfileChoice};

/// Catalog intents whose outcome is still tracked; the oldest is forgotten first.
pub(crate) const MAX_TRACKED: usize = 256;
/// Search results asked of each master.
pub(crate) const SEARCH_LIMIT: u16 = 50;

/// What a tracked catalog intent was for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Tracked {
    /// A master's model profiles.
    Profiles(MasterId),
    /// What a master offers (its modes).
    Info(MasterId),
    /// A title search on one master.
    Search(MasterId, String),
    /// A rename.
    Rename(Q<SessionId>),
    /// An archive.
    Archive(Q<SessionId>),
    /// An unarchive.
    Unarchive(Q<SessionId>),
    /// A delete.
    Delete(Q<SessionId>),
    /// A project registration.
    Register(MasterId),
    /// A project rename.
    RenameProject(Q<ProjectId>),
    /// A project archive.
    ArchiveProject(Q<ProjectId>),
    /// A project unarchive.
    UnarchiveProject(Q<ProjectId>),
    /// An active-branch switch.
    Branch(Q<SessionId>),
    /// A regenerate.
    Regenerate(Q<SessionId>),
    /// An edit and resend; the text comes back to the editor if it fails.
    Edit(Q<SessionId>, TurnId, String),
    /// A new model profile.
    AddProfile(MasterId),
    /// A replaced profile key.
    ProfileSecret(MasterId),
    /// An edited model profile.
    UpdateProfile(MasterId),
    /// A model catalogue page, numbered by the profile form.
    Models(MasterId, u64),
}

/// A user message being edited for resend.
pub(crate) struct EditDraft {
    /// The session.
    pub(crate) session: Q<SessionId>,
    /// The turn the edit supersedes.
    pub(crate) turn: TurnId,
    /// The edited text.
    pub(crate) content: text_editor::Content,
}

impl fmt::Debug for EditDraft {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EditDraft")
            .field("session", &self.session)
            .field("turn", &self.turn)
            .finish_non_exhaustive()
    }
}

/// Title-search answers for one query, per master.
#[derive(Clone, Debug, Default)]
pub(crate) struct SearchResults {
    /// The query they answer, trimmed.
    pub(crate) query: String,
    /// Rows by master, as each answered.
    pub(crate) rows: HashMap<MasterId, Vec<SessionRow>>,
}

/// Catalog state of the shell.
#[derive(Debug, Default)]
pub(crate) struct Catalog {
    pub(crate) wizard: Option<super::wizard::Wizard>,
    /// Modes and profiles each master reported.
    pub(crate) offers: HashMap<MasterId, Offers>,
    /// Masters asked for their offers on the current connection.
    pub(crate) requested: HashSet<MasterId>,
    /// Masters whose offer read failed on this connection; asked again only
    /// on reconnect or an explicit refresh.
    pub(crate) offers_failed: HashSet<MasterId>,
    /// Tracked intents by id.
    pub(crate) tracked: BTreeMap<IntentId, Tracked>,
    /// Composer overrides per session, applied to every turn sent from it.
    pub(crate) overrides: HashMap<Q<SessionId>, TurnOverrides>,
    /// Whether archived projects and sessions are listed.
    pub(crate) show_archived: bool,
    /// The session whose action menu is open.
    pub(crate) menu: Option<Q<SessionId>>,
    /// The session being renamed and the new title.
    pub(crate) rename: Option<(Q<SessionId>, String)>,
    /// The session a delete waits on confirmation for.
    pub(crate) confirm_delete: Option<Q<SessionId>>,
    /// Master answers to the last submitted search.
    pub(crate) results: Option<SearchResults>,
    /// The project management dialog.
    pub(crate) dialog: Option<Dialog>,
    /// A user message being edited.
    pub(crate) edit: Option<EditDraft>,
}

impl Catalog {
    /// The overrides the composer applies to `session`'s next turns.
    pub(crate) fn overrides(&self, session: Q<SessionId>) -> TurnOverrides {
        self.overrides.get(&session).copied().unwrap_or_default()
    }

    /// Server rows answering `query`, once the search for it was submitted.
    pub(crate) fn results_for(&self, query: &str) -> impl Iterator<Item = &SessionRow> {
        self.results
            .iter()
            .filter(move |results| results.query == query.trim())
            .flat_map(|results| results.rows.values().flatten())
    }
}

/// Catalog events.
#[derive(Clone, Debug)]
pub(crate) enum CatalogMsg {
    Wizard(super::wizard::WizardMsg),
    /// Creates a session in a project.
    NewSession(Q<ProjectId>),
    /// Opens or closes a session's action menu.
    Menu(Q<SessionId>),
    /// Starts renaming a session.
    StartRename(Q<SessionId>),
    /// The new title changed.
    RenameInput(String),
    /// Sends the rename.
    RenameSubmit,
    /// Drops the rename.
    RenameCancel,
    /// Archives a session.
    Archive(Q<SessionId>),
    /// Unarchives a session.
    Unarchive(Q<SessionId>),
    /// Asks to confirm deleting a session.
    Delete(Q<SessionId>),
    /// Deletes the session waiting on confirmation.
    ConfirmDelete,
    /// Keeps it.
    CancelDelete,
    /// Lists or hides archived rows.
    ShowArchived(bool),
    /// Searches every connected master for the sidebar query.
    SearchSubmit,
    /// The project management dialog.
    Dialog(DialogMsg),
    /// Chooses the mode of the session's next turns.
    PickMode(Q<SessionId>, ModeChoice),
    /// Chooses the model profile of the session's next turns.
    PickProfile(Q<SessionId>, ProfileChoice),
    /// Moves the fork at `turn` to its earlier or later sibling.
    Branch {
        /// The session.
        session: Q<SessionId>,
        /// A turn on the active path with siblings.
        turn: TurnId,
        /// Later (`true`) or earlier sibling.
        later: bool,
    },
    /// Runs a turn again as a sibling.
    Regenerate(Q<SessionId>, TurnId),
    /// Starts editing a turn's message.
    EditStart(Q<SessionId>, TurnId),
    /// Edits the message.
    EditAction(text_editor::Action),
    /// Resends the edited message.
    EditSubmit,
    /// Drops the edit.
    EditCancel,
}
