//! A captured environment and what identifies it.
use crate::prelude::*;

use std::{collections::BTreeMap, fmt, path::PathBuf};

use exec::Environment;
use integrity_base::{DomainTag, EnvironmentIdentity, Sha256Hasher, SourceIdentity};

use crate::source::field;

/// How commands find their shell and programs; a change makes every identity new.
const SHELL_POLICY: &str = "/bin/sh -c; PATH=captured";

/// An immutable, filtered dev shell environment whose store paths are kept alive.
pub struct CapturedEnvironment {
    pub(crate) identity: EnvironmentIdentity,
    pub(crate) facts: Facts,
    /// The directory that holds the garbage collection root.
    pub(crate) directory: PathBuf,
}

/// Everything the identity covers, and the commit for display.
#[derive(Clone, Eq, PartialEq)]
pub(crate) struct Facts {
    pub(crate) source: SourceIdentity,
    pub(crate) revision: String,
    pub(crate) system: String,
    pub(crate) shell: String,
    pub(crate) variables: BTreeMap<String, String>,
}

impl Facts {
    pub(crate) fn identity(&self) -> EnvironmentIdentity {
        let mut hasher = Sha256Hasher::tagged(DomainTag::ENVIRONMENT_V1);
        hasher.update(self.source.as_bytes());
        for text in [self.system.as_str(), &self.shell, SHELL_POLICY] {
            field(&mut hasher, text.as_bytes());
        }
        for (name, value) in &self.variables {
            field(&mut hasher, name.as_bytes());
            field(&mut hasher, value.as_bytes());
        }
        EnvironmentIdentity::from_bytes(*hasher.finalize().as_bytes())
    }
}

impl CapturedEnvironment {
    /// Returns the identity.
    pub const fn identity(&self) -> EnvironmentIdentity {
        self.identity
    }

    /// Returns the identity of the source it was built from.
    pub const fn source(&self) -> SourceIdentity {
        self.facts.source
    }

    /// Returns the commit the source was read from.
    pub fn revision(&self) -> &str {
        &self.facts.revision
    }

    /// Returns Nix's name of the system.
    pub fn system(&self) -> &str {
        &self.facts.system
    }

    /// Returns the name of the dev shell.
    pub fn shell(&self) -> &str {
        &self.facts.shell
    }

    /// Returns the kept variables, sorted by name.
    pub fn variables(&self) -> impl Iterator<Item = (&str, &str)> {
        self.facts
            .variables
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }

    /// Returns the environment for a command: the standard one with the kept variables set.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidRequest`] if `exec` refuses a variable, which capture rules out.
    ///
    /// # Panics
    /// Never.
    pub fn environment(&self) -> Result<Environment, Error> {
        self.variables()
            .try_fold(Environment::standard(), |environment, (name, value)| {
                environment.set(name, value)
            })
            .map_err(|error| {
                env_nix_err!(InvalidRequest, "a captured variable is not usable", error)
            })
    }
}

impl fmt::Debug for CapturedEnvironment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CapturedEnvironment")
            .field("identity", &self.identity)
            .field("source", &self.facts.source)
            .field("revision", &self.facts.revision)
            .field("system", &self.facts.system)
            .field("shell", &self.facts.shell)
            .field("variables", &self.facts.variables.keys())
            .finish_non_exhaustive()
    }
}
