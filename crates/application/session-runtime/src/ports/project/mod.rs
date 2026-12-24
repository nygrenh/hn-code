//! The folder a session works in, resolved by master-runtime at activation.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::path::PathBuf;

use folder::{FileLimits, RepositoryPath};

/// The project folder (S3-1 §2.12): tools, commands and change tracking all use it.
///
/// A passive record: master-runtime fills it from the catalog when it activates the
/// session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectWorkspace {
    /// The user's project folder; the session never removes anything in it.
    pub folder: RepositoryPath,
    /// File bounds of the tools' confined handle.
    pub file_limits: FileLimits,
    /// The session's directory for a turn's snapshot, removed after the turn.
    pub tracking_dir: PathBuf,
    /// The session's scratch folder, created on first use. Kept until the session is deleted.
    pub scratch_dir: PathBuf,
    /// The master's data directory, hidden from tools and tracking.
    pub data_dir: PathBuf,
}
