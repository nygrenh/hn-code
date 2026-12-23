//! The immutable set of tools a script may call.
use crate::prelude::*;

use std::sync::Arc;

/// Mode-filtered native declarations a script may call; fixed for one invocation.
#[derive(Clone, Debug)]
pub struct CallableSet {
    descriptors: Arc<[ToolDescriptor]>,
    known: Arc<[ToolDescriptor]>,
}

impl CallableSet {
    /// Validates `descriptors`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] for a duplicate name, a delegated
    /// descriptor, `run_script`, or more than [`crate::MAX_TOOLS_PER_REQUEST`]
    /// entries. No side effects.
    pub fn try_new(descriptors: Vec<ToolDescriptor>) -> Result<Self, Error> {
        let bad = || agent_err!(InvalidRequest, "callable tool set is invalid");
        if descriptors.len() > MAX_TOOLS_PER_REQUEST {
            return Err(bad());
        }
        for (index, descriptor) in descriptors.iter().enumerate() {
            let name = descriptor.name().as_str();
            let repeated = descriptors
                .iter()
                .take(index)
                .any(|other| other.name().as_str() == name);
            if repeated || descriptor.class() != ToolClass::Native || name == RUN_SCRIPT_NAME {
                return Err(bad());
            }
        }
        let descriptors: Arc<[ToolDescriptor]> = descriptors.into();
        Ok(Self {
            known: Arc::clone(&descriptors),
            descriptors,
        })
    }

    /// Adds every tool whose earlier results a script may read, callable or not.
    #[must_use]
    pub fn with_known(mut self, known: impl Into<Arc<[ToolDescriptor]>>) -> Self {
        self.known = known.into();
        self
    }

    /// Returns the declarations, in the given order.
    pub fn descriptors(&self) -> &[ToolDescriptor] {
        &self.descriptors
    }

    /// Finds a declaration by exact name.
    pub fn get(&self, name: &str) -> Option<&ToolDescriptor> {
        self.descriptors
            .iter()
            .find(|descriptor| descriptor.name().as_str() == name)
    }

    /// Returns the known tools a script may not call: the mode refuses them.
    pub fn refused(&self) -> impl Iterator<Item = &ToolDescriptor> {
        self.known
            .iter()
            .filter(|tool| self.get(tool.name().as_str()).is_none())
    }

    /// Finds a declaration that explains an earlier result; the tool may not be callable.
    pub fn known(&self, name: &str) -> Option<&ToolDescriptor> {
        self.get(name).or_else(|| {
            self.known
                .iter()
                .find(|descriptor| descriptor.name().as_str() == name)
        })
    }
}
