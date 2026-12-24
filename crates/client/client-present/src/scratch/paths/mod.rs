//! Finds the scratch files that a text names.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::borrow::Cow;

/// Files offered at most; the folder itself leads to the others.
const MAX_PATHS: usize = 5;

/// The ways to write the variable that holds the session's own scratch folder.
const VARIABLES: [&str; 2] = ["$HN_CODE_SCRATCH/", "${HN_CODE_SCRATCH}/"];

/// Paths in the session's scratch folder that `text` names, in order and without repeats,
/// relative to the folder and with `/` between names.
///
/// A path counts when it starts with the scratch variable or with `root`, the folder's absolute
/// path when that is known: any other path may be somewhere else.
pub fn scratch_paths(text: &str, root: Option<&str>) -> Vec<String> {
    let windows = root.is_some_and(is_windows);
    // Both separators take one byte, so offsets stay valid.
    let slashes = |text| {
        if windows {
            Cow::Owned(str::replace(text, '\\', "/"))
        } else {
            Cow::Borrowed(text)
        }
    };
    let text = slashes(text);
    let root = root
        .map(slashes)
        .map(|root| format!("{}/", root.trim_end_matches('/')))
        .filter(|root| root.len() > 1);
    let variables = VARIABLES
        .into_iter()
        .flat_map(|name| text.match_indices(name));
    let absolute = root
        .iter()
        .flat_map(|root| text.match_indices(root.as_str()))
        .filter(|(at, _)| starts_path(text.get(..*at).unwrap_or_default()));
    let mut starts: Vec<_> = variables.chain(absolute).collect();
    starts.sort_by_key(|(at, _)| *at);
    let spans = code_spans(&text);
    let mut paths = Vec::new();
    for (at, start) in starts {
        let rest = text.get(at + start.len()..).unwrap_or_default();
        let path = match spans.iter().find(|(from, _)| *from == at) {
            // The span is the path, spaces included.
            Some((_, to)) => text.get(at + start.len()..*to).unwrap_or_default().trim(),
            None => {
                let end = rest.find(|ch: char| !in_path(ch)).unwrap_or(rest.len());
                // A sentence may end right after the path.
                rest.get(..end).unwrap_or_default().trim_end_matches('.')
            }
        };
        let path = path.trim_end_matches('/');
        if paths.len() < MAX_PATHS && usable(path) && !paths.iter().any(|known| known == path) {
            paths.push(path.to_owned());
        }
    }
    paths
}

/// Whether `root` is a path of a Windows master: a drive or a network share.
fn is_windows(root: &str) -> bool {
    let mut chars = root.chars();
    let drive =
        chars.next().is_some_and(|ch| ch.is_ascii_alphabetic()) && chars.next() == Some(':');
    drive || root.starts_with("\\\\")
}

/// Whether an absolute path can start after `before`, rather than go on with a longer one.
fn starts_path(before: &str) -> bool {
    !before
        .chars()
        .next_back()
        .is_some_and(|ch| ch != '=' && (in_path(ch) || matches!(ch, '\\' | ':' | '}' | ')')))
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

/// Where the content of each Markdown code span on one line starts and ends.
fn code_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut line_start = 0;
    for line in text.split_inclusive('\n') {
        let mut at = 0;
        while let Some((from, ticks)) = next_ticks(line, at) {
            at = from + ticks;
            let mut look = at;
            while let Some((to, closing)) = next_ticks(line, look) {
                look = to + closing;
                if closing == ticks {
                    let content = line.get(at..to).unwrap_or_default();
                    let padding = content.len() - content.trim_start().len();
                    spans.push((line_start + at + padding, line_start + to));
                    at = look;
                    break;
                }
            }
        }
        line_start += line.len();
    }
    spans
}

/// The next run of backticks in `line` from `at`: where it starts and how long it is.
fn next_ticks(line: &str, at: usize) -> Option<(usize, usize)> {
    let rest = line.get(at..)?;
    let from = rest.find('`')?;
    let ticks = rest.get(from..)?.bytes().take_while(|byte| *byte == b'`');
    Some((at + from, ticks.count()))
}
