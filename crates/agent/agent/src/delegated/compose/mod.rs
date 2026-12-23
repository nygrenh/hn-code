//! Composition of the native registry with the single delegated entry.
use crate::prelude::*;

use std::{fmt, sync::Arc};

use super::DelegatedTool;

/// What a tool name resolves to.
pub enum Dispatch<'a> {
    /// An ordinary tool; callable only as a child of a script.
    Native(&'a dyn Tool),
    /// The delegated tool; the only one a model may call.
    Delegated(&'a dyn DelegatedTool),
    /// No tool has this name.
    Unknown,
}

/// A validated native registry plus the one delegated tool.
///
/// The model is offered only the delegated descriptor; native tools are
/// callable inside scripts.
pub struct ToolComposition {
    native: Arc<dyn ToolRegistry>,
    delegated: Arc<dyn DelegatedTool>,
    advertised: Vec<ToolDescriptor>,
}

impl ToolComposition {
    /// Validates and composes.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when a native name repeats, a
    /// native descriptor is delegated-class or named `run_script`, the
    /// registry resolves `run_script`, a registry entry is missing or its
    /// tool's own descriptor differs from the listed one, or the delegated
    /// descriptor is not delegated-class `run_script`. No side effects.
    pub fn try_new(
        native: Arc<dyn ToolRegistry>,
        delegated: Arc<dyn DelegatedTool>,
    ) -> Result<Self, Error> {
        let bad = |message: &'static str| agent_err!(InvalidRequest, message);
        let listed = native.descriptors();
        for (index, descriptor) in listed.iter().enumerate() {
            let name = descriptor.name().as_str();
            if descriptor.class() != ToolClass::Native || name == RUN_SCRIPT_NAME {
                return Err(bad("native registry holds a non-native tool"));
            }
            if listed
                .iter()
                .take(index)
                .any(|other| other.name().as_str() == name)
            {
                return Err(bad("two tools share a name"));
            }
            match native.get(name) {
                Some(tool) if tool.descriptor() == descriptor => {}
                _ => return Err(bad("tool descriptor does not match its implementation")),
            }
        }
        if native.get(RUN_SCRIPT_NAME).is_some() {
            return Err(bad("run_script is in the native registry"));
        }
        let descriptor = delegated.descriptor();
        if descriptor.class() != ToolClass::Delegated
            || descriptor.name().as_str() != RUN_SCRIPT_NAME
        {
            return Err(bad("delegated tool descriptor is invalid"));
        }
        let advertised = vec![descriptor.clone()];
        Ok(Self {
            native,
            delegated,
            advertised,
        })
    }

    /// Returns the descriptors offered to the model: `run_script` only.
    pub fn advertised(&self) -> &[ToolDescriptor] {
        &self.advertised
    }

    /// Returns every native descriptor; mode policy filters these.
    pub fn native_descriptors(&self) -> &[ToolDescriptor] {
        self.native.descriptors()
    }

    /// Resolves an exact name.
    pub fn dispatch(&self, name: &str) -> Dispatch<'_> {
        if name == RUN_SCRIPT_NAME {
            return Dispatch::Delegated(self.delegated.as_ref());
        }
        self.native
            .get(name)
            .map_or(Dispatch::Unknown, Dispatch::Native)
    }

    /// Builds the callable set from the native descriptors `allowed` accepts.
    ///
    /// # Errors
    ///
    /// As [`CallableSet::try_new`]; unreachable for a validated composition.
    pub fn callables(
        &self,
        allowed: impl Fn(&ToolDescriptor) -> bool,
    ) -> Result<CallableSet, Error> {
        let kept = self
            .native
            .descriptors()
            .iter()
            .filter(|descriptor| allowed(descriptor))
            .cloned()
            .collect();
        Ok(CallableSet::try_new(kept)?.with_known(self.native.descriptors()))
    }

    /// Returns the delegated tool's prompt text for `callables`.
    ///
    /// # Errors
    ///
    /// As [`DelegatedTool::prompt_fragment`].
    pub fn prompt_fragment(&self, callables: &CallableSet) -> Result<String, Error> {
        self.delegated.prompt_fragment(callables)
    }
}

impl fmt::Debug for ToolComposition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ToolComposition")
            .field("native", &self.native.descriptors())
            .field("delegated", self.delegated.descriptor())
            .finish()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ToolComposition>();
};
