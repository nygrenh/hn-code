//! Versioned, bounded encoding and decoding of GUI state.
use crate::prelude::*;

use serde_json::{Map, Value};

use super::stored::{
    StoredLayout, StoredNode, StoredSettings, StoredWorkspace, shown_from_stored, shown_to_stored,
};
use super::{Loaded, MAX_STATE_BYTES, STATE_VERSION, StateWarning, UiState, WorkspaceState};
use crate::dock::Node;
use crate::layouts::Layout;
use crate::settings::Settings;

/// Parses the current versioned state file, field by field. Oversized files and
/// unsupported versions return defaults with a warning and are never migrated.
pub(crate) fn parse(bytes: &[u8]) -> Loaded {
    let mut loaded = Loaded::default();
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_STATE_BYTES {
        loaded.warnings.push(StateWarning::TooLarge);
        return loaded;
    }
    let root = match serde_json::from_slice::<Map<String, Value>>(bytes) {
        Ok(root) => root,
        Err(_) => {
            loaded.warnings.push(StateWarning::Corrupt);
            return loaded;
        }
    };
    if root.get("version").and_then(Value::as_u64) != Some(u64::from(STATE_VERSION)) {
        loaded.warnings.push(StateWarning::Version);
        return loaded;
    }
    let state = &mut loaded.state;
    let field = |name: &str| root.get(name).cloned();

    let layout = field("layout").and_then(|v| serde_json::from_value::<StoredNode>(v).ok());
    let shown = field("shown").and_then(|v| serde_json::from_value::<Vec<bool>>(v).ok());
    match (
        layout.map(|l| Node::try_from(&l)),
        shown.map(|s| shown_from_stored(&s)),
    ) {
        (Some(Ok(layout)), Some(Ok(shown))) => {
            state.layout = layout;
            state.shown = shown;
        }
        (None, None) => {}
        _ => loaded.warnings.push(StateWarning::Layout),
    }
    match field("sidebar").map(|v| v.as_bool()) {
        Some(Some(on)) => state.sidebar = on,
        Some(None) => loaded.warnings.push(StateWarning::Sidebar),
        None => {}
    }
    match field("settings").map(|v| {
        serde_json::from_value::<StoredSettings>(v)
            .ok()
            .and_then(|s| Settings::try_from(&s).ok())
    }) {
        Some(Some(settings)) => state.settings = settings,
        Some(None) => loaded.warnings.push(StateWarning::Settings),
        None => {}
    }
    if let Some(list) = field("layouts") {
        let entries = serde_json::from_value::<Vec<Value>>(list).unwrap_or_default();
        let total = entries.len();
        state.layouts = entries
            .into_iter()
            .filter_map(|v| serde_json::from_value::<StoredLayout>(v).ok())
            .filter_map(|l| Layout::try_from(&l).ok())
            .collect();
        if state.layouts.len() != total {
            loaded.warnings.push(StateWarning::SavedLayout);
        }
    }
    match field("workspace").and_then(|value| {
        serde_json::from_value::<StoredWorkspace>(value)
            .ok()
            .and_then(|stored| WorkspaceState::try_from(&stored).ok())
    }) {
        Some(workspace) => state.workspace = workspace,
        None => loaded.warnings.push(StateWarning::Workspace),
    }
    loaded
}

/// The bounded file contents for `state`.
///
/// # Errors
///
/// Returns `ErrorKind::LocalState` if serialization exceeds the file limit, a
/// workspace identity is invalid or duplicated, or JSON encoding fails. It does
/// not write to the filesystem.
pub(crate) fn render(state: &UiState) -> Result<Vec<u8>, Error> {
    let text_bytes = state
        .workspace
        .composer_drafts
        .iter()
        .map(|draft| draft.text.len())
        .chain(
            state
                .workspace
                .recovered_messages
                .iter()
                .map(|message| message.text.len()),
        )
        .fold(0_u64, |total, length| {
            total.saturating_add(u64::try_from(length).unwrap_or(u64::MAX))
        });
    let layout_name_bytes = state.layouts.iter().fold(0_u64, |total, layout| {
        total.saturating_add(u64::try_from(layout.name.len()).unwrap_or(u64::MAX))
    });
    let entry_count = state
        .layouts
        .len()
        .saturating_add(state.workspace.collapsed_projects.len())
        .saturating_add(state.workspace.composer_drafts.len())
        .saturating_add(state.workspace.recovered_messages.len())
        .saturating_add(state.workspace.setup.len())
        .saturating_add(
            state
                .workspace
                .setup
                .iter()
                .map(|setup| setup.skipped.len())
                .fold(0_usize, usize::saturating_add),
        );
    let minimal_entry_bytes = u64::try_from(entry_count)
        .unwrap_or(u64::MAX)
        .saturating_mul(2);
    if text_bytes
        .saturating_add(layout_name_bytes)
        .saturating_add(minimal_entry_bytes)
        > MAX_STATE_BYTES
    {
        return Err(gui_err!(LocalState, "ui state is too large to save"));
    }
    let layouts: Vec<StoredLayout> = state.layouts.iter().map(StoredLayout::from).collect();
    let workspace = StoredWorkspace::try_from(&state.workspace)?;
    let root = serde_json::json!({
        "version": STATE_VERSION,
        "layout": StoredNode::from(&state.layout),
        "shown": shown_to_stored(&state.shown),
        "sidebar": state.sidebar,
        "settings": StoredSettings::from(&state.settings),
        "layouts": layouts,
        "workspace": workspace,
    });
    let mut writer = BoundedStateBytes::default();
    if let Err(error) = serde_json::to_writer_pretty(&mut writer, &root) {
        if writer.too_large {
            return Err(gui_err!(LocalState, "ui state is too large to save"));
        }
        return Err(gui_err!(LocalState, "ui state could not be encoded", error));
    }
    Ok(writer.bytes)
}

#[derive(Default)]
struct BoundedStateBytes {
    bytes: Vec<u8>,
    too_large: bool,
}

impl std::io::Write for BoundedStateBytes {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let current = u64::try_from(self.bytes.len()).unwrap_or(u64::MAX);
        let incoming = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if current.saturating_add(incoming) > MAX_STATE_BYTES {
            self.too_large = true;
            return Err(std::io::Error::other("state exceeds the file size limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
