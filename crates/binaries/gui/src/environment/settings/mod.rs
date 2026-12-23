//! The dev shell and input paths being typed.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{EnvironmentChange, EnvironmentStateView};

const DEFAULT_SHELL: &str = "default";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Settings {
    pub(crate) shell: String,
    /// Paths separated by commas.
    pub(crate) inputs: String,
    saved: (String, String),
    revision: Option<u32>,
}

impl Settings {
    /// Starts from what is configured.
    pub(crate) fn new(state: Option<&EnvironmentStateView>) -> Self {
        let shell = state.map_or_else(|| DEFAULT_SHELL.to_owned(), |state| state.shell.clone());
        let inputs = state.map_or_else(String::new, |state| state.inputs.join(", "));
        Self {
            saved: (shell.clone(), inputs.clone()),
            shell,
            inputs,
            revision: state.map(|state| state.revision),
        }
    }

    pub(crate) fn dirty(&self) -> bool {
        (&self.shell, &self.inputs) != (&self.saved.0, &self.saved.1)
    }

    /// Whether a dev shell is named.
    pub(crate) fn complete(&self) -> bool {
        !self.shell.trim().is_empty()
    }

    /// The change against the revision the form was opened on.
    pub(crate) fn change(&self) -> EnvironmentChange {
        let inputs = self.inputs.split(',').map(str::trim);
        EnvironmentChange::Configure {
            expected_revision: self.revision,
            shell: self.shell.trim().to_owned(),
            inputs: inputs
                .filter(|path| !path.is_empty())
                .map(str::to_owned)
                .collect(),
        }
    }
}
