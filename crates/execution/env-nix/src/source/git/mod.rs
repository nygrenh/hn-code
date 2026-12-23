//! Reading committed files without checking anything out.
use crate::prelude::*;

use std::{ffi::OsStr, path::Path};

use process_tree_base::TreeReaper;
use tokio::process::Command;

use super::{InputSet, MAX_SOURCE_BYTES, MAX_SOURCE_FILES, SourceFile, is_plain};
use crate::process::{self, Control};

/// Most bytes of a file listing.
const MAX_LISTING: usize = 1024 * 1024;
/// Room for the header `cat-file` writes before each file.
const HEADER: usize = 128;
/// What git needs of the environment; repository redirections are left out.
const INHERITED: &[&str] = &["PATH", "HOME", "XDG_CONFIG_HOME", "SystemRoot"];

/// Queries of the repository around one folder.
pub(crate) struct Git<'a> {
    pub(crate) program: &'a OsStr,
    pub(crate) root: &'a Path,
    pub(crate) reaper: &'a TreeReaper,
    pub(crate) control: &'a Control,
}

struct Entry {
    id: String,
    size: usize,
    path: String,
    executable: bool,
}

impl Git<'_> {
    /// Returns the current commit and every committed file `inputs` covers.
    pub(super) async fn files(
        &self,
        inputs: &InputSet,
    ) -> Result<(String, Vec<SourceFile>), Error> {
        let head = ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"];
        let revision = text(self.query(&head, Vec::new(), HEADER).await?)?;
        let revision = revision.trim().to_owned();
        let mut tree = vec!["ls-tree", "-r", "-z", "-l", &revision, "--"];
        tree.extend(inputs.paths());
        let entries = entries(&text(self.query(&tree, Vec::new(), MAX_LISTING).await?)?)?;
        for path in inputs.required() {
            let covered = entries.iter().any(|entry| {
                entry
                    .path
                    .strip_prefix(path)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            });
            if !covered {
                return Err(env_nix_err!(
                    UnpinnedSource,
                    format!("`{path}` is not in the current commit")
                ));
            }
        }
        let mut others = vec!["ls-files", "--others", "--exclude-standard", "-z", "--"];
        others.extend(inputs.paths());
        let others = text(self.query(&others, Vec::new(), MAX_LISTING).await?)?;
        if let Some(path) = others.split('\0').find(|path| !path.is_empty()) {
            return Err(env_nix_err!(
                DirtySource,
                format!("`{}` is not committed", path.escape_debug())
            ));
        }
        let files = self.contents(entries).await?;
        Ok((revision, files))
    }

    async fn contents(&self, entries: Vec<Entry>) -> Result<Vec<SourceFile>, Error> {
        let ids: String = entries
            .iter()
            .map(|entry| format!("{}\n", entry.id))
            .collect();
        let limit = MAX_SOURCE_BYTES + entries.len() * HEADER;
        let bytes = self
            .query(&["cat-file", "--batch"], ids.into_bytes(), limit)
            .await?;
        let mut rest = bytes.as_slice();
        let mut files = Vec::with_capacity(entries.len());
        for entry in entries {
            let header = format!("{} blob {}\n", entry.id, entry.size);
            let (bytes, after) = rest
                .strip_prefix(header.as_bytes())
                .and_then(|rest| rest.split_at_checked(entry.size))
                .ok_or_else(unexpected)?;
            rest = after.strip_prefix(b"\n").ok_or_else(unexpected)?;
            files.push(SourceFile {
                path: entry.path,
                executable: entry.executable,
                bytes: bytes.to_vec(),
            });
        }
        Ok(files)
    }

    async fn query(
        &self,
        arguments: &[&str],
        input: Vec<u8>,
        limit: usize,
    ) -> Result<Vec<u8>, Error> {
        let mut command = Command::new(self.program);
        command
            .current_dir(self.root)
            .env_clear()
            .envs(INHERITED.iter().filter_map(|name| Some((name, std::env::var_os(name)?))))
            .env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            // Declared paths are names, never patterns.
            .env("GIT_LITERAL_PATHSPECS", "1")
            .args(["-c", "core.fsmonitor=false", "-c", "core.untrackedCache=false"])
            .args(arguments);
        let output = process::run(&mut command, input, limit, self.reaper, self.control).await?;
        if !output.status.success() {
            return Err(env_nix_err!(
                UnpinnedSource,
                "the project folder has no readable git commit"
            ));
        }
        Ok(output.stdout)
    }
}

/// Parses `mode type id size\tpath` entries.
fn entries(listing: &str) -> Result<Vec<Entry>, Error> {
    let mut entries = Vec::new();
    let mut total = 0_usize;
    for line in listing.split('\0').filter(|line| !line.is_empty()) {
        let (head, path) = line.split_once('\t').ok_or_else(unexpected)?;
        let mut head = head.split_whitespace();
        let (Some(mode), Some(_), Some(id), Some(size)) =
            (head.next(), head.next(), head.next(), head.next())
        else {
            return Err(unexpected());
        };
        let executable = match mode {
            "100644" => false,
            "100755" => true,
            _ => {
                return Err(env_nix_err!(
                    UnpinnedSource,
                    format!(
                        "`{}` is a link or a submodule, which cannot be pinned",
                        path.escape_debug()
                    )
                ));
            }
        };
        if !is_plain(path) {
            return Err(env_nix_err!(
                UnpinnedSource,
                format!("`{}` has an unsupported name", path.escape_debug())
            ));
        }
        let size = size.parse().map_err(|error| {
            env_nix_err!(InvalidOutput, "git listed an unexpected file size", error)
        })?;
        total = total.saturating_add(size);
        entries.push(Entry {
            id: id.to_owned(),
            size,
            path: path.to_owned(),
            executable,
        });
    }
    if entries.len() > MAX_SOURCE_FILES || total > MAX_SOURCE_BYTES {
        return Err(env_nix_err!(
            TooLarge,
            format!(
                "the declared inputs have {} files with {total} bytes; the limits are \
                 {MAX_SOURCE_FILES} files and {MAX_SOURCE_BYTES} bytes",
                entries.len()
            )
        ));
    }
    Ok(entries)
}

fn text(bytes: Vec<u8>) -> Result<String, Error> {
    String::from_utf8(bytes)
        .map_err(|error| env_nix_err!(UnpinnedSource, "a file name is not utf-8", error))
}

fn unexpected() -> Error {
    env_nix_err!(InvalidOutput, "git answered in an unexpected format")
}
