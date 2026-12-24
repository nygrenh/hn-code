//! Which variables of a dev shell commands get.
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use crate::nix::store_paths;

pub(crate) use secret::redact;

mod secret;

/// Most names one allowlist holds.
pub const MAX_VARIABLES: usize = 64;
/// Most bytes of one value.
pub const MAX_VALUE_BYTES: usize = 64 * 1024;
/// Most bytes of all names and values together.
pub const MAX_TOTAL_BYTES: usize = 128 * 1024;
const MAX_NAME_BYTES: usize = 128;
const PATH: &str = "PATH";

/// What [`VariableAllowlist::default`] allows: where compilers and tools look for things.
pub const DEFAULT_VARIABLES: &[&str] = &[
    PATH,
    "PKG_CONFIG_PATH",
    "CC",
    "CXX",
    "LD",
    "AR",
    "NIX_CC",
    "NIX_BINTOOLS",
    "NIX_CFLAGS_COMPILE",
    "NIX_LDFLAGS",
    "NIX_CC_WRAPPER_TARGET_HOST_x86_64_unknown_linux_gnu",
    "NIX_CC_WRAPPER_TARGET_HOST_aarch64_unknown_linux_gnu",
    "NIX_BINTOOLS_WRAPPER_TARGET_HOST_x86_64_unknown_linux_gnu",
    "NIX_BINTOOLS_WRAPPER_TARGET_HOST_aarch64_unknown_linux_gnu",
    "CMAKE_PREFIX_PATH",
    "CMAKE_INCLUDE_PATH",
    "CMAKE_LIBRARY_PATH",
    "LIBCLANG_PATH",
    "RUST_SRC_PATH",
    "PYTHONPATH",
    "XDG_DATA_DIRS",
];

/// Names that belong to the user or the sandbox, or that make a shell run code.
const RESERVED: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "PWD",
    "OLDPWD",
    "TMP",
    "TEMP",
    "TMPDIR",
    "TEMPDIR",
    "NIX_BUILD_TOP",
    "ENV",
    "BASH_ENV",
    "HN_CODE_SCRATCH",
    "BASHOPTS",
    "SHELLOPTS",
    "PROMPT_COMMAND",
    "PS4",
    "IFS",
    "LD_PRELOAD",
    "LD_AUDIT",
    "DYLD_INSERT_LIBRARIES",
    "shellHook",
];

/// The names a capture may keep. `PATH` is always among them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VariableAllowlist(BTreeSet<String>);

impl VariableAllowlist {
    /// Allows exactly `names` and `PATH`.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidRequest`] for a name that is not an identifier, is reserved
    /// for the user or the shell, or sounds like a credential, and for too many names.
    ///
    /// # Panics
    /// Never.
    pub fn new(names: impl IntoIterator<Item = String>) -> Result<Self, Error> {
        let mut allowed = BTreeSet::from([PATH.to_owned()]);
        for name in names {
            let identifier = name.len() <= MAX_NAME_BYTES
                && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !identifier {
                return Err(env_nix_err!(InvalidRequest, "a variable name is invalid"));
            }
            if RESERVED.contains(&name.as_str()) || secret::is_secret_name(&name) {
                return Err(env_nix_err!(
                    InvalidRequest,
                    format!("variable `{name}` cannot be allowed")
                ));
            }
            allowed.insert(name);
        }
        if allowed.len() > MAX_VARIABLES {
            return Err(env_nix_err!(
                InvalidRequest,
                format!("at most {MAX_VARIABLES} variables can be allowed")
            ));
        }
        Ok(Self(allowed))
    }

    /// Returns the allowed names, sorted.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }
}

impl Default for VariableAllowlist {
    fn default() -> Self {
        Self(
            DEFAULT_VARIABLES
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
        )
    }
}

#[derive(Deserialize)]
struct Printed {
    variables: BTreeMap<String, Variable>,
}

#[derive(Deserialize)]
struct Variable {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    value: serde_json::Value,
}

/// Keeps the allowed, exported variables of a printed dev shell.
pub(crate) fn filter(
    printed: &[u8],
    allowed: &VariableAllowlist,
) -> Result<BTreeMap<String, String>, Error> {
    // The parser's error may quote a value, so it is not passed on.
    let Ok(printed) = serde_json::from_slice::<Printed>(printed) else {
        return Err(env_nix_err!(
            InvalidOutput,
            "nix printed an unexpected dev shell"
        ));
    };
    let mut kept = BTreeMap::new();
    for (name, variable) in printed.variables {
        if variable.kind == "exported"
            && allowed.0.contains(&name)
            && let serde_json::Value::String(value) = variable.value
        {
            kept.insert(name, value);
        }
    }
    check(&kept)?;
    Ok(kept)
}

/// Applies every rule that does not need the store.
pub(crate) fn check(variables: &BTreeMap<String, String>) -> Result<(), Error> {
    let mut total = 0_usize;
    for (name, value) in variables {
        total = total.saturating_add(name.len()).saturating_add(value.len());
        if value.len() > MAX_VALUE_BYTES || total > MAX_TOTAL_BYTES {
            return Err(env_nix_err!(
                TooLarge,
                format!(
                    "variable `{name}` passes the limit of {MAX_VALUE_BYTES} bytes for one \
                     value or {MAX_TOTAL_BYTES} bytes for all"
                )
            ));
        }
        if value.contains('\0') {
            return Err(env_nix_err!(
                InvalidOutput,
                format!("variable `{name}` holds a nul byte")
            ));
        }
        if secret::holds_secret(value) {
            return Err(env_nix_err!(
                Secret,
                format!("variable `{name}` looks like it holds a credential")
            ));
        }
    }
    let path = variables.get(PATH).map(String::as_str).unwrap_or_default();
    // A relative entry would find programs in whatever folder a command runs.
    if path.is_empty() || !path.split(':').all(|entry| entry.starts_with('/')) {
        return Err(env_nix_err!(
            InvalidOutput,
            "the dev shell's `PATH` is empty or has a relative entry"
        ));
    }
    Ok(())
}

/// Refuses a value that names a store path garbage collection could remove.
pub(crate) fn check_rooted(
    variables: &BTreeMap<String, String>,
    closure: &BTreeSet<String>,
) -> Result<(), Error> {
    for (name, value) in variables {
        if store_paths(value).any(|path| !closure.contains(path)) {
            return Err(env_nix_err!(
                UnpinnedSource,
                format!("variable `{name}` names a store path the dev shell does not depend on")
            ));
        }
    }
    Ok(())
}
