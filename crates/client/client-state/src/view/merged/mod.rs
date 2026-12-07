//! Shared ordering and provenance for multi-master views.
use crate::prelude::*;

use std::cmp::Reverse;
use std::sync::Arc;

use id_base::MasterId;

use super::{AttentionView, ConnectionView, MasterPhase, SessionListView, ViewSource};

/// One master's contribution to the merged lists.
#[derive(Clone, Debug)]
pub struct MasterListPart {
    /// Registry label, if set.
    pub label: Option<String>,
    /// Connection facts.
    pub connection: ConnectionView,
    /// Projects and sessions.
    pub list: Arc<SessionListView>,
    /// Attention feed.
    pub attention: Arc<AttentionView>,
}

/// One master in the merged view.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MasterRow {
    /// The master.
    pub id: MasterId,
    /// Registry label, connection label, or the master's own name.
    pub label: String,
    /// Connection phase.
    pub phase: MasterPhase,
    /// Whether this master's session list came from the offline cache.
    pub cached: bool,
    /// Largest blob chunk the connection negotiated.
    pub max_blob_chunk: Option<u32>,
}

/// Session, connection and attention facts for all registered masters.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MergedMasters {
    /// Projects by name and sessions by descending activity.
    pub list: SessionListView,
    /// Registered masters by label.
    pub masters: Vec<MasterRow>,
    /// Every master's current attention entries, newest first.
    pub attention: AttentionView,
}

impl MergedMasters {
    /// Merges master-qualified rows, retaining all attention entries.
    pub fn merge(parts: impl IntoIterator<Item = MasterListPart>) -> Self {
        let mut merged = Self::default();
        for part in parts {
            let MasterListPart {
                label,
                connection,
                list,
                attention,
            } = part;
            let first = merged.masters.is_empty();
            let label = [label, Some(connection.label), connection.master_name]
                .into_iter()
                .flatten()
                .find(|label| !label.trim().is_empty())
                .unwrap_or_default();
            let cached = list.source == ViewSource::Cache;
            merged.masters.push(MasterRow {
                id: connection.master,
                label,
                phase: connection.phase,
                cached,
                max_blob_chunk: connection.max_blob_chunk,
            });
            merged.list.loaded = (first || merged.list.loaded) && list.loaded;
            if cached {
                merged.list.source = ViewSource::Cache;
            }
            merged.list.projects.extend(list.projects.iter().cloned());
            merged.list.sessions.extend(list.sessions.iter().cloned());
            merged.attention.loaded = (first || merged.attention.loaded) && attention.loaded;
            merged.attention.followed = (first || merged.attention.followed) && attention.followed;
            merged
                .attention
                .entries
                .extend(attention.entries.iter().cloned());
        }
        merged
            .masters
            .sort_by(|a, b| (&a.label, a.id).cmp(&(&b.label, b.id)));
        merged
            .list
            .projects
            .sort_by(|a, b| (&a.name, a.id).cmp(&(&b.name, b.id)));
        merged
            .list
            .sessions
            .sort_by_key(|row| (Reverse(row.last_activity), row.id));
        merged
            .attention
            .entries
            .sort_by_key(|entry| (Reverse(entry.at), entry.session));
        merged
    }
}
