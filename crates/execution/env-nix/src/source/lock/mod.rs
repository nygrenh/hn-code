//! Which locked flake inputs are bound to content.
use crate::prelude::*;

use serde_json::{Map, Value};

/// The lock file format this crate understands.
const VERSION: u64 = 7;

/// Refuses a lock file with an input that is local, mutable or not hashed.
///
/// A flake without inputs has no lock file. Nix itself refuses one that is missing
/// or does not match `flake.nix`.
pub(super) fn check(lock: Option<&[u8]>) -> Result<(), Error> {
    let Some(lock) = lock else {
        return Ok(());
    };
    let lock: Value = serde_json::from_slice(lock)
        .map_err(|error| env_nix_err!(UnpinnedSource, "flake.lock is not valid json", error))?;
    if lock.get("version").and_then(Value::as_u64) != Some(VERSION) {
        return Err(env_nix_err!(
            UnpinnedSource,
            "flake.lock has an unsupported version"
        ));
    }
    let nodes = lock.get("nodes").and_then(Value::as_object);
    let nodes = nodes.ok_or_else(|| env_nix_err!(UnpinnedSource, "flake.lock has no nodes"))?;
    let root = lock.get("root").and_then(Value::as_str);
    for (name, node) in nodes.iter().filter(|(name, _)| Some(name.as_str()) != root) {
        let locked = node.get("locked").and_then(Value::as_object);
        if !locked.is_some_and(is_bound) {
            return Err(env_nix_err!(
                UnpinnedSource,
                format!(
                    "flake input `{}` is local or not pinned",
                    name.escape_debug()
                )
            ));
        }
    }
    Ok(())
}

fn is_bound(locked: &Map<String, Value>) -> bool {
    let text = |name: &str| locked.get(name).and_then(Value::as_str);
    let hashed = text("narHash").is_some_and(|hash| hash.starts_with("sha256-"));
    let revision = text("rev").is_some_and(|rev| {
        matches!(rev.len(), 40 | 64) && rev.bytes().all(|byte| byte.is_ascii_hexdigit())
    });
    let remote = text("url").is_some_and(|url| {
        ["https://", "http://", "ssh://"]
            .iter()
            .any(|scheme| url.starts_with(scheme))
    });
    match text("type") {
        Some("github" | "gitlab" | "sourcehut") => hashed && revision,
        Some("git") => hashed && revision && remote,
        Some("tarball" | "file") => hashed && remote,
        // A relative path is part of the flake that names it, so it shares its pin.
        Some("path") => text("path").is_some_and(|path| {
            path == "." || super::is_plain(path.strip_prefix("./").unwrap_or(path))
        }),
        _ => false,
    }
}
