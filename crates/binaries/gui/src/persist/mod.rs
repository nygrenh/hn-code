//! Layout and preferences saved between runs, in the client config directory.
//!
//! Loading is lenient: a missing, oversized, unreadable or corrupt file, or any bad field,
//! yields defaults for that part plus a warning. Saving replaces the file atomically.
use crate::prelude::*;

use std::io::{Read as _, Write as _};
use std::path::Path;

use serde_json::{Map, Value};

use crate::dock::{Node, Panes};
use crate::layouts::{self, Layout};
use crate::settings::Settings;

use stored::{StoredLayout, StoredNode, StoredSettings, shown_from_stored, shown_to_stored};

mod stored;

/// Largest state file read; anything bigger is treated as corrupt.
pub(crate) const MAX_STATE_BYTES: u64 = 1024 * 1024;

/// Everything the GUI keeps between runs.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct UiState {
    pub(crate) layout: Node,
    pub(crate) shown: Panes<bool>,
    pub(crate) sidebar: bool,
    pub(crate) settings: Settings,
    pub(crate) layouts: Vec<Layout>,
}

impl Default for UiState {
    fn default() -> Self {
        let layout = layouts::default_layout();
        Self {
            layout: layout.tree,
            shown: layout.shown,
            sidebar: true,
            settings: Settings::default(),
            layouts: Vec::new(),
        }
    }
}

/// A loaded state and what had to be replaced by defaults.
#[derive(Debug, Default)]
pub(crate) struct Loaded {
    pub(crate) state: UiState,
    pub(crate) warnings: Vec<StateWarning>,
}

#[derive(Clone, Debug)]
pub(crate) enum StateWarning {
    Read(std::sync::Arc<Error>),
    Corrupt,
    Layout,
    Sidebar,
    Settings,
    SavedLayout,
}

impl StateWarning {
    pub(crate) fn wording(&self) -> client_present::Wording {
        use client_present::Wording;
        match self {
            Self::Read(error) => Wording::label("Window preferences could not be read")
                .with_detail(error.to_string()),
            Self::Corrupt => {
                Wording::label("Saved preferences are unreadable. Defaults are in use")
            }
            Self::Layout => Wording::label("The window layout could not be restored"),
            Self::Sidebar => Wording::label("The sidebar preference could not be restored"),
            Self::Settings => Wording::label("Appearance settings could not be restored"),
            Self::SavedLayout => Wording::label("A saved layout could not be restored"),
        }
    }
}

/// Loads the state at `path`; never fails, see the module docs.
///
/// Blocks on file I/O; call it before the event loop starts.
pub(crate) fn load(path: &Path) -> Loaded {
    match read(path) {
        Ok(Some(bytes)) => parse(&bytes),
        Ok(None) => Loaded::default(),
        Err(error) => Loaded {
            state: UiState::default(),
            warnings: vec![StateWarning::Read(std::sync::Arc::new(error))],
        },
    }
}

/// The file's bytes, `None` when it does not exist.
fn read(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(gui_err!(
                LocalState,
                "ui state file could not be opened",
                error
            ));
        }
    };
    let mut bytes = Vec::new();
    file.take(MAX_STATE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| gui_err!(LocalState, "ui state file could not be read", error))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_STATE_BYTES {
        return Err(gui_err!(
            LocalState,
            "ui state file is too large; using defaults"
        ));
    }
    Ok(Some(bytes))
}

/// Parses a state file, field by field.
pub(crate) fn parse(bytes: &[u8]) -> Loaded {
    let mut loaded = Loaded::default();
    let root = match serde_json::from_slice::<Map<String, Value>>(bytes) {
        Ok(root) => root,
        Err(_) => {
            loaded.warnings.push(StateWarning::Corrupt);
            return loaded;
        }
    };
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
    loaded
}

/// The file contents for `state`.
pub(crate) fn render(state: &UiState) -> Result<Vec<u8>, Error> {
    let layouts: Vec<StoredLayout> = state.layouts.iter().map(StoredLayout::from).collect();
    let root = serde_json::json!({
        "layout": StoredNode::from(&state.layout),
        "shown": shown_to_stored(&state.shown),
        "sidebar": state.sidebar,
        "settings": StoredSettings::from(&state.settings),
        "layouts": layouts,
    });
    serde_json::to_vec_pretty(&root)
        .map_err(|error| gui_err!(LocalState, "ui state could not be encoded", error))
}

/// Writes `state` to `path` through a temporary file and a rename.
///
/// # Errors
/// [`ErrorKind::LocalState`] when the directory, temporary file or rename fails; the previous
/// file is then left as it was.
pub(crate) fn save(path: &Path, state: &UiState) -> Result<(), Error> {
    let bytes = render(state)?;
    let local = |what: &'static str| move |error: std::io::Error| gui_err!(LocalState, what, error);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(local("ui state directory could not be created"))?;
    }
    let tmp = path.with_extension("json.tmp");
    let mut file =
        std::fs::File::create(&tmp).map_err(local("ui state file could not be created"))?;
    file.write_all(&bytes)
        .map_err(local("ui state file could not be written"))?;
    file.sync_all()
        .map_err(local("ui state file could not be flushed"))?;
    drop(file);
    std::fs::rename(&tmp, path).map_err(local("ui state file could not be replaced"))
}
