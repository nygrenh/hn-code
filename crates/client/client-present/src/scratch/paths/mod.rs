//! Finds the scratch files that a text names.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

/// Files offered at most; the folder itself leads to the others.
const MAX_PATHS: usize = 5;

/// The ways to write the variable that holds the session's own scratch folder.
const ROOTS: [&str; 2] = ["$HN_CODE_SCRATCH/", "${HN_CODE_SCRATCH}/"];

/// Paths in the session's scratch folder that `text` names, in order and without repeats.
///
/// Only paths that start with the scratch variable count: any other path may be somewhere else.
pub fn scratch_paths(text: &str) -> Vec<String> {
    let mut found: Vec<(usize, String)> = Vec::new();
    for root in ROOTS {
        for (at, _) in text.match_indices(root) {
            let rest = text.get(at + root.len()..).unwrap_or_default();
            let end = rest.find(|ch: char| !in_path(ch)).unwrap_or(rest.len());
            // A sentence may end right after the path.
            let path = rest
                .get(..end)
                .unwrap_or_default()
                .trim_end_matches(['.', '/']);
            if usable(path) {
                found.push((at, path.to_owned()));
            }
        }
    }
    found.sort_by_key(|(at, _)| *at);
    let mut paths = Vec::new();
    for (_, path) in found {
        if paths.len() < MAX_PATHS && !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

/// Quotes, brackets and spaces end a path, as they do in Markdown and in a shell.
fn in_path(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '/' | '.' | '-' | '_' | '+' | '@' | '=' | '%' | '~')
}

fn usable(path: &str) -> bool {
    !path.is_empty()
        && path
            .split('/')
            .all(|name| !name.is_empty() && name != "." && name != "..")
}
