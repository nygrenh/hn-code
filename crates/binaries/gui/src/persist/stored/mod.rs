//! The UI state file's own representation and its explicit conversions.
use crate::prelude::*;

use serde::{Deserialize, Serialize};

use crate::dock::{Axis, Node, PANE_COUNT, Pane, Panes, SplitId};
use crate::layouts::Layout;
use crate::settings::{Accent, DesktopPolicy, Settings, ThemeMode};

pub(crate) use workspace::StoredWorkspace;
mod workspace;

/// A split tree as stored; panes by [`Pane::index`].
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) enum StoredNode {
    Leaf(usize),
    Split {
        id: u32,
        axis: StoredAxis,
        ratio: f32,
        a: Box<StoredNode>,
        b: Box<StoredNode>,
    },
}

/// A split axis as stored.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) enum StoredAxis {
    Row,
    Col,
}

/// Preferences as stored; missing fields take defaults.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct StoredSettings {
    ui_font: f32,
    code_font: f32,
    accent: String,
    theme: String,
    reduce_motion: bool,
    sidebar_width: f32,
    desktop: String,
}

/// A saved layout as stored.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct StoredLayout {
    name: String,
    tree: StoredNode,
    shown: Vec<bool>,
}

impl Default for StoredSettings {
    fn default() -> Self {
        Self::from(&Settings::default())
    }
}

impl From<&Node> for StoredNode {
    fn from(node: &Node) -> Self {
        match node {
            Node::Leaf(k) => Self::Leaf(k.index()),
            Node::Split {
                id,
                axis,
                ratio,
                a,
                b,
            } => Self::Split {
                id: id.get(),
                axis: match axis {
                    Axis::Row => StoredAxis::Row,
                    Axis::Col => StoredAxis::Col,
                },
                ratio: *ratio,
                a: Box::new(Self::from(a.as_ref())),
                b: Box::new(Self::from(b.as_ref())),
            },
        }
    }
}

impl TryFrom<&StoredNode> for Node {
    type Error = Error;

    /// Fails on an unknown pane or an invalid tree.
    fn try_from(stored: &StoredNode) -> Result<Self, Error> {
        let node = convert(stored)?;
        if node.is_valid() {
            Ok(node)
        } else {
            Err(gui_err!(
                LocalState,
                "stored layout is not a valid split tree"
            ))
        }
    }
}

fn convert(stored: &StoredNode) -> Result<Node, Error> {
    Ok(match stored {
        StoredNode::Leaf(k) => Node::Leaf(
            Pane::from_index(*k)
                .ok_or_else(|| gui_err!(LocalState, "stored layout names an unknown pane"))?,
        ),
        StoredNode::Split {
            id,
            axis,
            ratio,
            a,
            b,
        } => Node::split(
            SplitId::new(*id),
            match axis {
                StoredAxis::Row => Axis::Row,
                StoredAxis::Col => Axis::Col,
            },
            *ratio,
            convert(a)?,
            convert(b)?,
        ),
    })
}

/// Visibility flags as stored.
pub(crate) fn shown_to_stored(shown: &Panes<bool>) -> Vec<bool> {
    shown.into_values().to_vec()
}

/// Visibility flags from storage: one per pane, at least one set.
pub(crate) fn shown_from_stored(stored: &[bool]) -> Result<Panes<bool>, Error> {
    let flags: [bool; PANE_COUNT] = stored.try_into().map_err(|error| {
        gui_err!(
            LocalState,
            "stored pane visibility has the wrong length",
            error
        )
    })?;
    let shown = Panes::from(flags);
    if shown.count() == 0 {
        return Err(gui_err!(LocalState, "stored pane visibility shows nothing"));
    }
    Ok(shown)
}

impl From<&Settings> for StoredSettings {
    fn from(s: &Settings) -> Self {
        Self {
            ui_font: s.ui_font,
            code_font: s.code_font,
            accent: s.accent.name().into(),
            theme: s.theme.name().into(),
            reduce_motion: s.reduce_motion,
            sidebar_width: s.sidebar_width,
            desktop: s.desktop.name().into(),
        }
    }
}

impl TryFrom<&StoredSettings> for Settings {
    type Error = Error;

    /// Fails on an unknown accent or theme name; numbers are clamped.
    fn try_from(s: &StoredSettings) -> Result<Self, Error> {
        let accent = Accent::ALL
            .into_iter()
            .find(|a| a.name() == s.accent)
            .ok_or_else(|| gui_err!(LocalState, "stored accent is unknown"))?;
        let theme = ThemeMode::ALL
            .into_iter()
            .find(|t| t.name() == s.theme)
            .ok_or_else(|| gui_err!(LocalState, "stored theme mode is unknown"))?;
        let desktop = DesktopPolicy::ALL
            .into_iter()
            .find(|d| d.name() == s.desktop)
            .ok_or_else(|| gui_err!(LocalState, "stored desktop policy is unknown"))?;
        Ok(Self {
            ui_font: s.ui_font,
            code_font: s.code_font,
            accent,
            theme,
            reduce_motion: s.reduce_motion,
            sidebar_width: s.sidebar_width,
            desktop,
        }
        .sanitized())
    }
}

impl From<&Layout> for StoredLayout {
    fn from(l: &Layout) -> Self {
        Self {
            name: l.name.clone(),
            tree: StoredNode::from(&l.tree),
            shown: shown_to_stored(&l.shown),
        }
    }
}

impl TryFrom<&StoredLayout> for Layout {
    type Error = Error;

    /// Fails on an invalid tree, wrong visibility flags or an empty name.
    fn try_from(l: &StoredLayout) -> Result<Self, Error> {
        if l.name.trim().is_empty() {
            return Err(gui_err!(LocalState, "stored layout has no name"));
        }
        Ok(Self {
            name: l.name.clone(),
            tree: Node::try_from(&l.tree)?,
            shown: shown_from_stored(&l.shown)?,
        })
    }
}
