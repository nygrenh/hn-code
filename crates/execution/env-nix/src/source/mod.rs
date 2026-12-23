//! The declared input files of a dev shell, read from the current commit.
use crate::prelude::*;

use std::{
    collections::BTreeSet,
    fmt, fs, io,
    path::{Component, Path},
};

use integrity_base::{DomainTag, Sha256Hasher, SourceIdentity};

pub(crate) use git::Git;

mod git;
mod lock;

/// Most files a snapshot holds.
pub const MAX_SOURCE_FILES: usize = 2048;
/// Most bytes the files of a snapshot hold together.
pub const MAX_SOURCE_BYTES: usize = 16 * 1024 * 1024;
/// Most paths one input set declares.
const MAX_INPUTS: usize = 64;
const MAX_PATH_BYTES: usize = 1024;
const FLAKE: &str = "flake.nix";
const LOCK: &str = "flake.lock";

/// The files and directories a dev shell may read, relative to the project folder.
///
/// `flake.nix` and `flake.lock` always belong to it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InputSet(BTreeSet<String>);

impl InputSet {
    /// Declares `paths` besides the two flake files.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidRequest`] for an absolute or empty path, one with `.` or `..`
    /// components, a backslash or a control character, and for too many or too long paths.
    ///
    /// # Panics
    /// Never.
    pub fn new(paths: impl IntoIterator<Item = String>) -> Result<Self, Error> {
        let mut inputs = BTreeSet::from([FLAKE.to_owned(), LOCK.to_owned()]);
        for path in paths {
            if !is_plain(&path) {
                return Err(env_nix_err!(
                    InvalidRequest,
                    "an input path must be relative, without `.` or `..`"
                ));
            }
            inputs.insert(path);
        }
        if inputs.len() > MAX_INPUTS {
            return Err(env_nix_err!(
                InvalidRequest,
                format!("at most {MAX_INPUTS} input paths can be declared")
            ));
        }
        Ok(Self(inputs))
    }

    /// Returns the declared paths, sorted.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }

    /// Returns the declared paths a repository must have.
    fn required(&self) -> impl Iterator<Item = &str> {
        self.paths().filter(|path| *path != LOCK)
    }
}

/// Whether `path` is relative, normalized and safe to show.
fn is_plain(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH_BYTES
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && !path.split('/').any(|part| matches!(part, "" | "." | ".."))
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// One file of a snapshot.
pub(crate) struct SourceFile {
    pub(crate) path: String,
    pub(crate) executable: bool,
    pub(crate) bytes: Vec<u8>,
}

/// An immutable copy of the declared inputs at one commit.
pub struct SourceSnapshot {
    revision: String,
    inputs: InputSet,
    files: Vec<SourceFile>,
    identity: SourceIdentity,
}

impl SourceSnapshot {
    /// Reads `inputs` from the current commit of the repository around `root`.
    pub(crate) async fn read(git: &Git<'_>, inputs: &InputSet) -> Result<Self, Error> {
        let (revision, mut files) = git.files(inputs).await?;
        files.sort_by(|one, other| one.path.cmp(&other.path));
        let lock = files.iter().find(|file| file.path == LOCK);
        lock::check(lock.map(|file| file.bytes.as_slice()))?;
        let identity = identity(&files);
        Ok(Self {
            revision,
            inputs: inputs.clone(),
            files,
            identity,
        })
    }

    /// Returns the commit the files were read from.
    pub fn revision(&self) -> &str {
        &self.revision
    }

    /// Returns the identity of the contents.
    pub const fn identity(&self) -> SourceIdentity {
        self.identity
    }

    /// Returns what was declared.
    pub const fn inputs(&self) -> &InputSet {
        &self.inputs
    }

    /// Returns the path of every file, sorted.
    pub fn files(&self) -> impl Iterator<Item = &str> {
        self.files.iter().map(|file| file.path.as_str())
    }

    /// Compares every file with the folder. Blocks.
    pub(crate) fn differs_from(&self, root: &Path) -> Result<Option<&str>, Error> {
        for file in &self.files {
            if !same(&root.join(&file.path), file)
                .map_err(|error| env_nix_err!(Io, "cannot read a declared file", error))?
            {
                return Ok(Some(&file.path));
            }
        }
        Ok(None)
    }

    /// Writes the files below `directory`, which must be new. Blocks.
    pub(crate) fn write_to(&self, directory: &Path) -> io::Result<()> {
        for file in &self.files {
            let path = directory.join(&file.path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&path, &file.bytes)?;
            #[cfg(unix)]
            if file.executable {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
            }
        }
        Ok(())
    }
}

impl fmt::Debug for SourceSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SourceSnapshot")
            .field("revision", &self.revision)
            .field("inputs", &self.inputs)
            .field("files", &self.files.len())
            .field("identity", &self.identity)
            .finish()
    }
}

/// Compares without following a link at `path` and without reading a file of another size.
fn same(path: &Path, file: &SourceFile) -> io::Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(false);
        }
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.len() != file.bytes.len() as u64 {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if (metadata.permissions().mode() & 0o100 != 0) != file.executable {
            return Ok(false);
        }
    }
    Ok(fs::read(path)? == file.bytes)
}

fn identity(files: &[SourceFile]) -> SourceIdentity {
    let mut hasher = Sha256Hasher::tagged(DomainTag::ENVIRONMENT_SOURCE_V1);
    for file in files {
        field(&mut hasher, file.path.as_bytes());
        hasher.update(&[u8::from(file.executable)]);
        field(&mut hasher, &file.bytes);
    }
    SourceIdentity::from_bytes(*hasher.finalize().as_bytes())
}

/// Hashes `bytes` after their length, so that neighbours cannot be confused.
pub(crate) fn field(hasher: &mut Sha256Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}
