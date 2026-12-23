//! `run_script` for the master: Python scripts whose tool calls are governed children.
//!
//! [`ScriptTool`] implements [`agent::DelegatedTool`]. Each script runs in a fresh,
//! sandboxed `hn-code-script-host` process that can only ask; this crate decides what
//! an answer is allowed to be. The helper reports where each call stands in the source,
//! and an effect reaches the engine only when that proves the script awaits it.
//!
//! The helper process belongs to a [`process_tree_base::TreeReaper`] whenever its
//! invocation is dropped, so permits and session fences follow the real process.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    script_err {
        InvalidTool,
        InvalidValue,
        Launch,
        HelperLost,
        Protocol,
        Deadline
    }
);

pub use catalog::{OmittedTool, ScriptCatalog};
pub use host::sibling_helper;
pub use tool::{ScriptTool, ScriptToolConfig, SessionOperations};

mod catalog;
mod effects;
mod host;
mod prompt;
mod render;
mod run;
mod tool;
mod value;
mod wire;

pub mod prelude;
pub mod re_exports;

/// The effect table, for the fuzz workspace only.
#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod fuzzing {
    pub use crate::effects::{CallKind, Intent, Intents, may_start};
}
