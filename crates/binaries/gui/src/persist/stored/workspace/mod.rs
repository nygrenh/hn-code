//! Workspace preferences as a versioned, JSON-specific representation.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use serde::{Deserialize, Serialize};

use client_state::re_exports::{MasterId, ProjectId, SessionId};

mod convert;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StoredWorkspace {
    active_session: Option<StoredSession>,
    collapsed_projects: Vec<StoredProject>,
    active_pane: Option<usize>,
    composer_drafts: Vec<StoredDraft>,
    recovered_messages: Vec<StoredRecoveredMessage>,
    next_recovery_id: Option<u64>,
    selected_setup_master: Option<MasterId>,
    setup: Vec<StoredSetupProgress>,
    checklist_dismissed: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredSession {
    master: MasterId,
    session: SessionId,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredProject {
    master: MasterId,
    project: ProjectId,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredDraft {
    session: StoredSession,
    text: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredRecoveredMessage {
    id: u64,
    session: StoredSession,
    text: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredSetupProgress {
    master: MasterId,
    skipped: Vec<StoredStep>,
    completed: bool,
    device_name_pending: bool,
}

#[derive(Clone, Copy, Deserialize, Eq, Hash, PartialEq, Serialize)]
enum StoredStep {
    Master,
    Device,
    Model,
    Project,
    Session,
}
