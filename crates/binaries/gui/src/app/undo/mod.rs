//! Short lived, single use undo actions for reversible local UI changes.
use crate::prelude::*;

use std::time::{Duration, Instant};

use iced::Task;

use crate::app::Message;
use crate::app::workbench::LayoutState;
use crate::layouts::Layout;
use crate::settings::Settings;
use client_state::re_exports::{ProjectId, SessionId};
use client_state::view::{
    Intent, IntentId, IntentReply, Mutation, ProjectView, Q, RemoteSource, Replayed,
    SessionListView, SessionRow, ViewSource,
};

const UNDO_WINDOW: Duration = Duration::from_secs(8);
const MAX_PENDING_ARCHIVES: usize = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct UndoToken(u64);

#[cfg(test)]
impl UndoToken {
    pub(crate) const fn new(n: u64) -> Self {
        Self(n)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Undo {
    pub(crate) label: String,
    pub(crate) token: UndoToken,
    expires: Instant,
    snapshot_version: Option<u64>,
    change: Change,
}

#[derive(Clone, Debug)]
enum Change {
    Layout {
        before: LayoutState,
        after: LayoutState,
    },
    Layouts {
        before: Vec<Layout>,
        after: Vec<Layout>,
    },
    Settings {
        before: Settings,
        after: Settings,
        version: u64,
    },
    UnarchiveProject {
        project: Q<ProjectId>,
        revision: u32,
    },
    UnarchiveSession {
        session: Q<SessionId>,
        head_seq: u64,
    },
}

#[derive(Clone, Debug)]
pub(crate) enum PendingArchive {
    Project(ProjectView),
    Session(SessionRow),
}

#[derive(Clone, Debug)]
pub(crate) struct PendingArchiveState {
    archive: PendingArchive,
    submitted_snapshot_version: u64,
    confirmed_at: Option<Instant>,
    outcome: Option<ConfirmedArchive>,
}

#[derive(Clone, Debug)]
enum ConfirmedArchive {
    Project(ProjectView),
    Session(SessionRow),
}

impl Undo {
    fn new(label: impl Into<String>, change: Change) -> Self {
        Self {
            label: label.into(),
            token: UndoToken(0),
            expires: Instant::now() + UNDO_WINDOW,
            snapshot_version: None,
            change,
        }
    }

    pub(crate) fn active(&self, now: Instant) -> bool {
        now < self.expires
    }

    pub(crate) fn layout(
        before: LayoutState,
        after: LayoutState,
        label: impl Into<String>,
    ) -> Self {
        Self::new(label, Change::Layout { before, after })
    }

    pub(crate) fn layouts(
        before: Vec<Layout>,
        after: Vec<Layout>,
        label: impl Into<String>,
    ) -> Self {
        Self::new(label, Change::Layouts { before, after })
    }

    pub(crate) fn settings(before: Settings, after: Settings, version: u64) -> Self {
        Self::new(
            "Settings reset",
            Change::Settings {
                before,
                after,
                version,
            },
        )
    }

    pub(crate) fn project_archive(project: &ProjectView, snapshot_version: u64) -> Self {
        let mut undo = Self::new(
            format!("Project archived · {}", project.name),
            Change::UnarchiveProject {
                project: project.id,
                revision: project.revision,
            },
        );
        undo.snapshot_version = Some(snapshot_version);
        undo
    }

    pub(crate) fn session_archive(row: &SessionRow, snapshot_version: u64) -> Self {
        let mut undo = Self::new(
            format!("Session archived · {}", row.title),
            Change::UnarchiveSession {
                session: row.id,
                head_seq: row.head_seq,
            },
        );
        undo.snapshot_version = Some(snapshot_version);
        undo
    }
}

impl crate::app::App {
    pub(crate) fn set_undo(&mut self, undo: Undo) {
        self.next_undo_token = self.next_undo_token.wrapping_add(1);
        let mut undo = undo;
        undo.token = UndoToken(self.next_undo_token);
        self.report(crate::app::Event::Undo(crate::app::feedback::UndoOffer {
            token: undo.token,
            label: undo.label.clone(),
            expires: undo.expires,
        }));
        self.undo = Some(undo);
    }

    fn clear_undo(&mut self) {
        self.undo = None;
        self.feedback.drop_undo();
    }

    pub(crate) fn run_undo(&mut self, token: UndoToken) {
        if self.undo.as_ref().is_none_or(|undo| undo.token != token) {
            return;
        }
        let Some(undo) = self.undo.take() else { return };
        self.feedback.drop_undo();
        if !undo.active(Instant::now()) {
            return;
        }
        match undo.change {
            Change::Layout { before, after } => {
                if !self.workbench.restore(before, &after) {
                    self.undo_unavailable();
                }
            }
            Change::Layouts { before, after } => {
                if !self.workbench.restore_saved(before, &after) {
                    self.undo_unavailable();
                }
            }
            Change::Settings {
                before,
                after,
                version,
            } => {
                if !self
                    .appearance
                    .restore(before, after, version, Instant::now())
                {
                    self.undo_unavailable();
                }
            }
            Change::UnarchiveProject { project, revision } => {
                let current = owning_catalog(&self.model, project.master())
                    .and_then(|list| list.projects.iter().find(|row| row.id == project).cloned());
                if current.is_some_and(|row| row.archived && row.revision == revision) {
                    let _ = self.submit(Intent::Mutate(Mutation::UnarchiveProject {
                        project,
                        expected_revision: revision,
                    }));
                } else {
                    self.undo_unavailable();
                }
            }
            Change::UnarchiveSession { session, head_seq } => {
                if owning_catalog(&self.model, session.master()).is_some_and(|list| {
                    list.sessions
                        .iter()
                        .any(|row| row.id == session && row.archived && row.head_seq == head_seq)
                }) {
                    let _ = self.submit(Intent::Mutate(Mutation::UnarchiveSession { session }));
                } else {
                    self.undo_unavailable();
                }
            }
        }
    }

    fn undo_unavailable(&mut self) {
        self.report(crate::app::Event::Hint(
            crate::app::feedback::Hint::UndoUnavailable,
        ));
    }

    pub(crate) fn project_archive_snapshot(&self, project: Q<ProjectId>) -> Option<ProjectView> {
        owning_catalog(&self.model, project.master())?
            .projects
            .iter()
            .find(|row| row.id == project && !row.archived)
            .cloned()
    }

    pub(crate) fn session_archive_snapshot(&self, session: Q<SessionId>) -> Option<SessionRow> {
        owning_catalog(&self.model, session.master())?
            .sessions
            .iter()
            .find(|row| row.id == session && !row.archived)
            .cloned()
    }

    pub(crate) fn pending_archive(&mut self, id: IntentId, archive: PendingArchive) {
        if self.pending_archives.len() >= MAX_PENDING_ARCHIVES {
            self.pending_archives.clear();
        }
        self.pending_archives.insert(
            id,
            PendingArchiveState {
                archive,
                submitted_snapshot_version: self.model.snapshot.version(),
                confirmed_at: None,
                outcome: None,
            },
        );
    }

    pub(crate) fn archive_finished(&mut self, id: IntentId, reply: Option<&IntentReply>) {
        let confirmed = match reply {
            Some(IntentReply::Project(project, Replayed::No)) if project.archived => {
                Some(ConfirmedArchive::Project(project.clone()))
            }
            Some(IntentReply::Session(session, Replayed::No)) if session.archived => {
                Some(ConfirmedArchive::Session(session.clone()))
            }
            _ => None,
        };
        let Some(outcome) = confirmed else {
            self.pending_archives.remove(&id);
            return;
        };
        if let Some(pending) = self.pending_archives.get_mut(&id) {
            let matches_target = match (&pending.archive, &outcome) {
                (PendingArchive::Project(before), ConfirmedArchive::Project(row)) => {
                    let mut expected = before.clone();
                    expected.archived = true;
                    expected.revision.checked_add(1).is_some_and(|revision| {
                        expected.revision = revision;
                        expected == *row
                    })
                }
                (PendingArchive::Session(before), ConfirmedArchive::Session(row)) => {
                    let mut expected = before.clone();
                    expected.archived = true;
                    expected == *row
                }
                _ => false,
            };
            if matches_target {
                pending.confirmed_at = Some(Instant::now());
                pending.outcome = Some(outcome);
            } else {
                self.pending_archives.remove(&id);
            }
        }
        self.update_archive_undo();
    }

    pub(crate) fn update_archives(&mut self) {
        self.update_archive_undo();
        self.invalidate_session_undo();
    }

    fn update_archive_undo(&mut self) {
        let mut ready = Vec::new();
        let mut discard = Vec::new();
        for (id, pending) in &self.pending_archives {
            if pending
                .confirmed_at
                .is_some_and(|at| at.elapsed() >= UNDO_WINDOW)
            {
                discard.push(*id);
                continue;
            }
            let master = match &pending.archive {
                PendingArchive::Project(project) => project.id.master(),
                PendingArchive::Session(session) => session.id.master(),
            };
            let Some(current) = owning_catalog(&self.model, master) else {
                continue;
            };
            let exact = pending
                .outcome
                .as_ref()
                .is_some_and(|outcome| match outcome {
                    ConfirmedArchive::Project(expected) => {
                        current.projects.iter().any(|row| row == expected)
                    }
                    ConfirmedArchive::Session(expected) => {
                        current.sessions.iter().any(|row| row == expected)
                    }
                });
            if exact && self.model.snapshot.version() > pending.submitted_snapshot_version {
                let Some(outcome) = pending.outcome.as_ref() else {
                    continue;
                };
                let undo = match outcome {
                    ConfirmedArchive::Project(row) => {
                        Undo::project_archive(row, self.model.snapshot.version())
                    }
                    ConfirmedArchive::Session(row) => {
                        Undo::session_archive(row, self.model.snapshot.version())
                    }
                };
                ready.push((*id, undo));
            }
        }
        for (id, undo) in ready {
            self.pending_archives.remove(&id);
            self.set_undo(undo);
        }
        for id in discard {
            self.pending_archives.remove(&id);
        }
    }

    fn invalidate_session_undo(&mut self) {
        let Some(undo) = self.undo.as_ref() else {
            return;
        };
        let Change::UnarchiveSession { session, .. } = undo.change else {
            return;
        };
        let Some(version) = undo.snapshot_version else {
            return;
        };
        if self.model.snapshot.version() <= version {
            return;
        }
        let Some(current) = owning_catalog(&self.model, session.master()) else {
            return;
        };
        if !current
            .sessions
            .iter()
            .any(|row| row.id == session && row.archived)
        {
            self.clear_undo();
        }
    }

    pub(crate) fn undo_expire(&mut self, now: Instant) {
        if self.undo.as_ref().is_some_and(|undo| !undo.active(now)) {
            self.clear_undo();
        }
    }
}

fn owning_catalog(
    model: &crate::model::Model,
    master: client_state::re_exports::MasterId,
) -> Option<std::sync::Arc<SessionListView>> {
    let remote = model.snapshot.master(master)?.session_list_remote();
    if remote.source != RemoteSource::Live || remote.fetch != client_state::view::Fetch::Idle {
        return None;
    }
    let list = remote.value?;
    (list.loaded && list.source == ViewSource::Master).then_some(list)
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    use super::*;
    use crate::app::FeedbackMsg;
    use crate::dock::Pane;

    fn app() -> crate::app::App {
        crate::app::App::new(
            crate::demo::model().unwrap(),
            crate::persist::UiState::default(),
            true,
            None,
        )
    }

    #[test]
    fn an_offered_undo_starts_one_timer_that_clears_it_once_due() {
        let mut app = app();
        drop(app.update(Message::TogglePane(Pane::Queue)));
        assert_eq!(app.update(Message::ResetLayout).units(), 1);
        assert_eq!(app.update(Message::ToggleSidebar).units(), 0);
        let stale = app.feedback.generation() + 7;
        drop(app.update(Message::Feedback(FeedbackMsg::Expired(stale))));
        assert!(app.undo.is_some(), "a stale timer leaves a newer offer");
        assert_eq!(app.feedback.len(), 1);
        app.undo.as_mut().unwrap().expires = Instant::now();
        drop(app.update(Message::Feedback(FeedbackMsg::Expired(
            app.feedback.generation(),
        ))));
        assert!(app.undo.is_none());
        assert!(app.feedback.is_empty());
    }

    #[test]
    fn a_showing_undo_adds_no_subscription() {
        let mut app = app();
        drop(app.update(Message::TogglePane(Pane::Queue)));
        let idle = app.subscription().units();
        drop(app.update(Message::ResetLayout));
        assert!(app.undo.is_some());
        assert_eq!(app.subscription().units(), idle);
    }

    #[test]
    fn undo_expires_and_is_single_use() {
        let mut app = app();
        let before = app.appearance.settings();
        let after = Settings {
            accent: crate::settings::Accent::Teal,
            ..before
        };
        app.apply_settings(before);
        app.apply_settings(after);
        app.set_undo(Undo::settings(before, after, 2));
        app.run_undo(app.undo.as_ref().unwrap().token);
        assert_eq!(app.appearance.settings(), before);
        assert!(app.undo.is_none());
        app.run_undo(UndoToken(0));
        assert_eq!(app.appearance.settings(), before);

        let mut undo = Undo::settings(after, before, 3);
        undo.expires = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        app.set_undo(undo);
        app.run_undo(app.undo.as_ref().unwrap().token);
        assert_eq!(app.appearance.settings(), before);
        assert!(app.undo.is_none());
    }
}
