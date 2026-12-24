//! Whether a command visibly uses the scratch folder.
//!
//! A guard against mistakes, not attacks: scripts write scratch without asking, so a rule that
//! allows `python3` must not run what lies there. A program can still open scratch files that
//! its command line does not name, and a file can change between approval and start.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use std::{
    ffi::OsString,
    fs,
    path::{Component, Path, PathBuf},
};

/// Links followed in one path before it counts as leading into scratch.
const MAX_LINKS: usize = 40;

/// The scratch folder in its given and its link-free spelling.
pub(super) struct Scratch<'a> {
    given: &'a Path,
    real: PathBuf,
}

impl<'a> Scratch<'a> {
    pub(super) const fn new(given: &'a Path, real: PathBuf) -> Self {
        Self { given, real }
    }

    /// Whether the program or an argument of `argv`, started in `cwd`, names the folder or
    /// something in it. Blocking.
    pub(super) fn is_used(&self, cwd: &Path, argv: &[String]) -> bool {
        argv.iter().any(|word| {
            let value = word.split_once('=').map(|(_, value)| value);
            self.is_spelled_in(word)
                || std::iter::once(word.as_str())
                    .chain(value)
                    .filter(|path| !path.is_empty())
                    .any(|path| self.is_reached(&cwd.join(path)))
        })
    }

    /// Catches a full path glued to something, as in `-I/path` or `a:/path`.
    fn is_spelled_in(&self, word: &str) -> bool {
        [self.given, &self.real]
            .iter()
            .filter_map(|path| path.to_str())
            .any(|path| word.contains(path))
    }

    /// Both readings of `..` count: the system follows links first, some programs do not.
    fn is_reached(&self, path: &Path) -> bool {
        self.passes(path) || self.passes(&collapsed(path))
    }

    /// Whether `path` comes through the folder while its links are resolved one by one.
    fn passes(&self, path: &Path) -> bool {
        let mut real = PathBuf::new();
        let mut rest = parts(path);
        let mut links = 0_usize;
        while let Some(part) = rest.pop() {
            if part == ".." {
                real.pop();
                continue;
            }
            // A root or drive replaces what came before it.
            real.push(part);
            if let Ok(target) = fs::read_link(&real) {
                links += 1;
                if links > MAX_LINKS {
                    return true;
                }
                real.pop();
                rest.extend(parts(&target));
            }
            if real.starts_with(&self.real) || real.starts_with(self.given) {
                return true;
            }
        }
        // Finds other spellings of one name, as on a filesystem without case.
        fs::canonicalize(path).is_ok_and(|path| path.starts_with(&self.real))
    }
}

/// The components of `path`, last one first.
fn parts(path: &Path) -> Vec<OsString> {
    let parts = path.components().filter(|part| *part != Component::CurDir);
    let mut parts: Vec<OsString> = parts.map(|part| part.as_os_str().to_owned()).collect();
    parts.reverse();
    parts
}

/// `path` with each `..` taking away the name before it.
fn collapsed(path: &Path) -> PathBuf {
    let mut collapsed = PathBuf::new();
    for part in path.components() {
        if part == Component::ParentDir {
            collapsed.pop();
        } else {
            collapsed.push(part);
        }
    }
    collapsed
}
