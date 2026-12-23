//! The Nix command line, with none of the user's Nix settings.
use crate::prelude::*;

use std::{
    collections::BTreeSet,
    ffi::OsString,
    path::{Path, PathBuf},
};

use process_tree_base::TreeReaper;
use tokio::process::Command;

use crate::{
    process::{self, Control, Output},
    variables::redact,
};

/// The oldest version whose behaviour was proven.
const OLDEST: (u32, u32) = (2, 34);
const STORE: &str = "/nix/store/";
const HASH_CHARS: usize = 32;
const MAX_ANSWER: usize = 64 * 1024;
/// Most bytes of a printed dev shell; its shell functions are part of it.
const MAX_SHELL: usize = 8 * 1024 * 1024;
/// Most bytes of a closure listing.
const MAX_CLOSURE: usize = 4 * 1024 * 1024;
/// Longest error of Nix that is passed on, in characters.
const MAX_MESSAGE: usize = 300;
/// What Nix needs of the environment to reach its daemon and the network.
const INHERITED: &[&str] = &["PATH", "NIX_REMOTE", "NIX_SSL_CERT_FILE", "SSL_CERT_FILE"];
/// Applies to every evaluation: nothing is updated, looked up or trusted.
///
/// `--no-write-lock-file` must stay out: with it, Nix accepts a lock file that is stale.
const PINNED: &[&str] = &[
    "--no-update-lock-file",
    "--no-use-registries",
    "--option",
    "accept-flake-config",
    "false",
    "--option",
    "pure-eval",
    "true",
];

/// Finds `nix` on `PATH` or in the default profile. Reads the file system.
pub fn locate_nix() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .filter(|directory| directory.is_absolute())
        .chain([PathBuf::from("/nix/var/nix/profiles/default/bin")])
        .map(|directory| directory.join("nix"))
        .find(|program| program.is_file())
}

/// Returns Nix's name of this platform.
pub(crate) fn system() -> Result<&'static str, Error> {
    match (std::env::consts::ARCH, std::env::consts::OS) {
        ("x86_64", "linux") => Ok("x86_64-linux"),
        ("aarch64", "linux") => Ok("aarch64-linux"),
        ("x86_64", "macos") => Ok("x86_64-darwin"),
        ("aarch64", "macos") => Ok("aarch64-darwin"),
        _ => Err(env_nix_err!(
            UnsupportedPlatform,
            "nix dev shells are not available on this platform"
        )),
    }
}

/// Runs one Nix program.
pub(crate) struct Nix<'a> {
    pub(crate) program: &'a Path,
    /// The home directory Nix gets, for its caches.
    pub(crate) home: &'a Path,
    pub(crate) reaper: &'a TreeReaper,
    pub(crate) control: &'a Control,
}

impl Nix<'_> {
    /// Refuses other implementations and versions than those proven.
    pub(crate) async fn check_version(&self) -> Result<(), Error> {
        let answer = self.run(&["--version".into()], MAX_ANSWER).await?;
        let answer = String::from_utf8_lossy(&answer);
        let supported = answer
            .trim()
            .strip_prefix("nix (Nix) ")
            .and_then(|version| {
                let mut parts = version.split(|part: char| !part.is_ascii_digit());
                Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
            })
            .is_some_and(|version: (u32, u32)| version >= OLDEST);
        if supported {
            Ok(())
        } else {
            Err(env_nix_err!(
                UnsupportedVersion,
                format!("nix {}.{} or newer is needed", OLDEST.0, OLDEST.1)
            ))
        }
    }

    /// Copies `directory` into the store and returns its immutable path.
    pub(crate) async fn add_source(&self, directory: &Path) -> Result<String, Error> {
        let mut arguments = arguments(&["store", "add", "--name", "source"]);
        arguments.push(directory.into());
        let answer = self.run(&arguments, MAX_ANSWER).await?;
        single_store_path(&answer)
    }

    /// Builds the environment of `shell` and prints it; `profile` becomes its root.
    ///
    /// Nix creates the root before its process ends, while it still holds a temporary one.
    pub(crate) async fn print_shell(
        &self,
        source: &str,
        system: &str,
        shell: &str,
        profile: &Path,
    ) -> Result<Vec<u8>, Error> {
        let mut arguments = arguments(&["print-dev-env", "--json"]);
        arguments.extend(PINNED.iter().map(OsString::from));
        arguments.push("--profile".into());
        arguments.push(profile.into());
        // The leading dot takes exactly this attribute.
        arguments.push(format!("path:{source}#.devShells.{system}.{shell}").into());
        self.run(&arguments, MAX_SHELL).await
    }

    /// Returns every store path `path` keeps alive.
    pub(crate) async fn closure(&self, path: &str) -> Result<BTreeSet<String>, Error> {
        let arguments = arguments(&["path-info", "--recursive", path]);
        let answer = self.run(&arguments, MAX_CLOSURE).await?;
        let answer = String::from_utf8_lossy(&answer);
        Ok(answer.lines().map(|line| line.trim().to_owned()).collect())
    }

    async fn run(&self, arguments: &[OsString], limit: usize) -> Result<Vec<u8>, Error> {
        let mut command = Command::new(self.program);
        command
            .current_dir(self.home)
            .env_clear()
            .envs(INHERITED.iter().filter_map(|name| Some((name, std::env::var_os(name)?))))
            .env("LC_ALL", "C")
            .env("NO_COLOR", "1")
            .env("HOME", self.home)
            .env("XDG_CACHE_HOME", self.home.join("cache"))
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            // Holds the list of flake settings a user once trusted; ours stays empty.
            .env("XDG_DATA_HOME", self.home.join("data"))
            .env("XDG_STATE_HOME", self.home.join("state"))
            .env("NIX_USER_CONF_FILES", self.home.join("no-nix.conf"))
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(["--extra-experimental-features", "nix-command flakes"])
            .args(arguments);
        let output =
            process::run(&mut command, Vec::new(), limit, self.reaper, self.control).await?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            Err(explain(&output))
        }
    }
}

fn arguments(arguments: &[&str]) -> Vec<OsString> {
    arguments.iter().map(OsString::from).collect()
}

/// Turns the last error Nix printed into one safe line.
fn explain(output: &Output) -> Error {
    let stderr = String::from_utf8_lossy(&output.stderr);
    if stderr.contains("cannot connect to socket") || stderr.contains("cannot connect to daemon") {
        return env_nix_err!(Unavailable, "the nix daemon does not answer");
    }
    if stderr.contains("lock file changes") || stderr.contains("unlocked input") {
        return env_nix_err!(
            UnpinnedSource,
            "flake.lock does not pin every input of flake.nix; update and commit it"
        );
    }
    let line = stderr
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix("error: "))
        .unwrap_or("it gave no reason");
    let line: String = redact(line).chars().take(MAX_MESSAGE).collect();
    env_nix_err!(Evaluation, format!("nix failed: {line}"))
}

fn single_store_path(answer: &[u8]) -> Result<String, Error> {
    let answer = String::from_utf8_lossy(answer);
    let path = answer.trim();
    match store_paths(path).next() {
        Some(found) if found == path => Ok(path.to_owned()),
        _ => Err(env_nix_err!(
            InvalidOutput,
            "nix did not answer with a store path"
        )),
    }
}

/// Yields the store path at the start of every reference into the store in `text`.
///
/// A reference without a valid path is yielded as it is, so that no closure has it.
pub(crate) fn store_paths(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices(STORE).map(|(start, _)| {
        let rest = text.get(start..).unwrap_or_default();
        let name = rest.get(STORE.len()..).unwrap_or_default();
        let end = name
            .find(|c: char| !(c.is_ascii_alphanumeric() || "+-._?=".contains(c)))
            .unwrap_or(name.len());
        rest.get(..STORE.len() + end).unwrap_or_default()
    })
}

/// Whether `path` names one object of the store.
pub(crate) fn is_store_path(path: &str) -> bool {
    path.strip_prefix(STORE).is_some_and(|name| {
        name.as_bytes().get(HASH_CHARS) == Some(&b'-')
            && name
                .bytes()
                .take(HASH_CHARS)
                .all(|byte| byte.is_ascii_digit() || byte.is_ascii_lowercase())
            && store_paths(path).next() == Some(path)
    })
}
