//! The directory environments are kept in. Everything here blocks.
//!
//! `home/` is Nix's home, `staging/` the source being copied to the store, and
//! `kept/<n>/` one environment each: its root links and, once complete, its facts.
use crate::prelude::*;

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use integrity_base::{DIGEST_LEN, EnvironmentIdentity, SourceIdentity};
use serde::{Deserialize, Serialize};

use super::io_failed;
use crate::{
    captured::{CapturedEnvironment, Facts},
    nix::is_store_path,
    source::SourceSnapshot,
    variables,
};

const FACTS: &str = "environment.json";
/// Larger than any facts within the variable limits, escapes included.
const MAX_FACTS: u64 = 1024 * 1024;

#[derive(Clone)]
pub(super) struct Disk(PathBuf);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    identity: [u8; DIGEST_LEN],
    source: [u8; DIGEST_LEN],
    revision: String,
    system: String,
    shell: String,
    variables: BTreeMap<String, String>,
}

impl Disk {
    pub(super) const fn new(directory: PathBuf) -> Self {
        Self(directory)
    }

    pub(super) fn home(&self) -> PathBuf {
        self.0.join("home")
    }

    fn staging(&self) -> PathBuf {
        self.0.join("staging")
    }

    fn kept(&self) -> PathBuf {
        self.0.join("kept")
    }

    /// Creates the directories and returns what is kept, deleting what is not whole.
    pub(super) fn open(&self) -> Result<Vec<CapturedEnvironment>, Error> {
        for directory in [&self.home(), &self.kept()] {
            private_directory(directory).map_err(io_failed)?;
        }
        self.clear_staging()?;
        let mut environments: Vec<CapturedEnvironment> = Vec::new();
        for entry in fs::read_dir(self.kept()).map_err(io_failed)? {
            let directory = entry.map_err(io_failed)?.path();
            match load(&directory) {
                Some(found) if environments.iter().all(|e| e.identity != found.identity) => {
                    environments.push(found);
                }
                _ => {
                    tracing::warn!(directory = %directory.display(), "deleting an unusable environment");
                    self.remove(&directory)?;
                }
            }
        }
        Ok(environments)
    }

    /// Writes `snapshot` to the emptied staging directory.
    pub(super) fn stage(&self, snapshot: &SourceSnapshot) -> Result<PathBuf, Error> {
        self.clear_staging()?;
        private_directory(&self.staging()).map_err(io_failed)?;
        // Its own mode would become part of the store path.
        let source = self.staging().join("source");
        fs::create_dir(&source).map_err(io_failed)?;
        snapshot.write_to(&source).map_err(io_failed)?;
        Ok(source)
    }

    pub(super) fn clear_staging(&self) -> Result<(), Error> {
        delete(&self.staging()).map_err(io_failed)
    }

    /// Creates a new directory for one environment.
    ///
    /// Its name is final, because Nix registers the root by its path.
    pub(super) fn reserve(&self) -> Result<PathBuf, Error> {
        for number in 0_u32.. {
            let directory = self.kept().join(number.to_string());
            match fs::create_dir(&directory) {
                Ok(()) => return Ok(directory),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(io_failed(error)),
            }
        }
        Err(env_nix_err!(Io, "the environment directory is full"))
    }

    pub(super) fn root_link(directory: &Path) -> PathBuf {
        directory.join("profile")
    }

    /// Returns the store path the root in `directory` protects.
    pub(super) fn rooted(directory: &Path) -> Result<String, Error> {
        let target = fs::canonicalize(Self::root_link(directory)).map_err(io_failed)?;
        target
            .to_str()
            .filter(|path| is_store_path(path))
            .map(str::to_owned)
            .ok_or_else(|| env_nix_err!(InvalidOutput, "nix made an unexpected root"))
    }

    /// Writes the facts; only then the directory survives [`Self::open`].
    pub(super) fn save(environment: &CapturedEnvironment) -> Result<(), Error> {
        let facts = &environment.facts;
        let stored = Stored {
            identity: *environment.identity.as_bytes(),
            source: *facts.source.as_bytes(),
            revision: facts.revision.clone(),
            system: facts.system.clone(),
            shell: facts.shell.clone(),
            variables: facts.variables.clone(),
        };
        let bytes = serde_json::to_vec(&stored)
            .map_err(|error| env_nix_err!(Io, "cannot encode the environment", error))?;
        let partial = environment.directory.join("environment.partial");
        write_private(&partial, &bytes)
            .and_then(|()| fs::rename(&partial, environment.directory.join(FACTS)))
            .map_err(io_failed)
    }

    /// Deletes a directory of [`Self::reserve`]; its links are deleted, not followed.
    pub(super) fn remove(&self, directory: &Path) -> Result<(), Error> {
        if directory.parent() != Some(self.kept().as_path()) {
            return Err(env_nix_err!(Io, "not an environment directory"));
        }
        // Without its facts a partly deleted directory is never loaded again.
        for step in [directory.join(FACTS), directory.to_owned()] {
            delete(&step).map_err(io_failed)?;
        }
        Ok(())
    }
}

/// Loads one environment; `None` unless every part is there and consistent.
fn load(directory: &Path) -> Option<CapturedEnvironment> {
    let file = directory.join(FACTS);
    if fs::symlink_metadata(&file).ok()?.len() > MAX_FACTS {
        return None;
    }
    let stored: Stored = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
    let facts = Facts {
        source: SourceIdentity::from_bytes(stored.source),
        revision: stored.revision,
        system: stored.system,
        shell: stored.shell,
        variables: stored.variables,
    };
    variables::check(&facts.variables).ok()?;
    let identity = facts.identity();
    // `rooted` also fails when garbage collection removed the store path.
    let whole = identity == EnvironmentIdentity::from_bytes(stored.identity)
        && Disk::rooted(directory).is_ok();
    whole.then(|| CapturedEnvironment {
        identity,
        facts,
        directory: directory.to_owned(),
    })
}

fn private_directory(directory: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(directory)
}

fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    io::Write::write_all(&mut file, bytes)?;
    file.sync_all()
}

fn delete(path: &Path) -> io::Result<()> {
    let deleted = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) => Err(error),
    };
    match deleted {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        deleted => deleted,
    }
}
