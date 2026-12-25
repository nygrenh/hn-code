//! Sample content for `--demo`: client-state snapshots built in memory, never sent anywhere.
use crate::prelude::*;

use std::collections::HashMap;
use std::sync::Arc;

use client_state::re_exports::{MasterId, ProjectId, SessionId, Timestamp};
use client_state::view::{
    Actor, ContentView, MasterPhase, ProjectView, Q, SessionListView, SessionRow, SessionStatus,
    TitleSource, ViewSource,
};

use crate::live::prepare::Preparer;
use crate::model::{MasterRow, Model};

#[cfg(test)]
pub(crate) use stress::{OPEN_TEXT, Spec, stress};
pub(crate) use tools::show_sample;
#[cfg(test)]
pub(crate) use tools::stored;
use transcript::transcript;

#[cfg(test)]
pub(crate) mod choice;
pub(crate) mod environment;
#[cfg(test)]
pub(crate) mod plan;
#[cfg(test)]
mod script;
#[cfg(test)]
mod stress;
#[cfg(test)]
pub(crate) mod summary;
mod tools;
mod transcript;

/// Base of the sample clock: 2026-11-01T12:00:00Z.
const T0: i64 = 1_793_534_400_000;

fn id(tag: u8, n: u32) -> [u8; 16] {
    let number = u128::from(n) | u128::from(tag) << 120;
    number.to_be_bytes()
}

fn at(minutes: i64) -> Result<Timestamp, Error> {
    Timestamp::from_unix_millis(T0 + minutes * 60_000)
        .map_err(|error| gui_err!(LocalState, "demo timestamp is out of range", error))
}

fn text(s: &str) -> ContentView {
    ContentView::Inline(s.into())
}

/// The sample snapshots.
///
/// # Errors
/// [`ErrorKind::LocalState`] if a sample timestamp is out of range.
pub(crate) fn model() -> Result<Model, Error> {
    let master = MasterId::from_bytes([7; 32]);
    let project = |n: u8, name: &str, repo: &str| -> Result<ProjectView, Error> {
        Ok(ProjectView {
            id: Q::new(master, ProjectId::from_bytes(id(1, n.into()))),
            name: name.into(),
            repo_path: repo.into(),
            archived: false,
            created_by: Actor::Master,
            created_at: at(-10_000)?,
            revision: 1,
            environment: None,
        })
    };
    let projects = vec![
        project(1, "hn-code", "~/code/hn-code")?,
        project(2, "dotfiles", "~/dotfiles")?,
    ];
    let row =
        |n: u8, p: u8, title: &str, status: SessionStatus, ago: i64| -> Result<SessionRow, Error> {
            Ok(SessionRow {
                id: Q::new(master, SessionId::from_bytes(id(2, n.into()))),
                project: ProjectId::from_bytes(id(1, p.into())),
                title: title.into(),
                title_source: TitleSource::User,
                status,
                archived: false,
                unavailable: false,
                last_activity: at(-ago)?,
                head_seq: 0,
                queued: 0,
                pending_approvals: 0,
                oldest_approval: None,
                created_by: Actor::Master,
                created_at: at(-ago - 60)?,
            })
        };
    let sessions = vec![
        row(1, 1, "Port the GUI shell", SessionStatus::Running, 1)?,
        row(2, 1, "Explain the session actor", SessionStatus::Idle, 45)?,
        row(3, 2, "Tidy fish prompt", SessionStatus::Error, 300)?,
        row(4, 1, "Bound the outbox", SessionStatus::Idle, 1_440)?,
    ];
    let first = sessions.first().map(|s| s.id);
    let mut transcripts = HashMap::new();
    if let Some(first) = first {
        transcripts.insert(first, Arc::new(transcript(first)?));
    }
    let mut model = Model {
        list: SessionListView {
            projects,
            sessions,
            loaded: true,
            source: ViewSource::Master,
        },
        transcripts,
        queues: HashMap::new(),
        unsaved: std::collections::HashSet::new(),
        masters: vec![MasterRow {
            id: master,
            label: "demo".into(),
            phase: MasterPhase::Ready,
            cached: false,
            max_blob_chunk: Some(32 * 1024),
        }],
        ..Model::default()
    };
    model.prepared = Preparer::default().prepare(&model);
    Ok(model)
}
