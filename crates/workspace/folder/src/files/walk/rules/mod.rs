//! Git ignore rules read from inside the root, with git's precedence.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use super::super::path::GIT_DIR;
use ignore::{
    Match,
    gitignore::{Gitignore, GitignoreBuilder},
};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

const IGNORE_FILE: &str = ".gitignore";
/// Larger ignore files have no effect.
const MAX_FILE_BYTES: u64 = 128 * 1024;
/// Rule bytes one walk compiles; files past it have no effect.
const MAX_TOTAL_BYTES: u64 = 1024 * 1024;
const BOM: &[u8] = b"\xef\xbb\xbf";

/// The rules that apply in one directory: its own file first, then those above.
#[derive(Clone, Default)]
pub(super) struct Rules(Option<Arc<Level>>);

struct Level {
    /// The directory the patterns are relative to.
    base: PathBuf,
    matcher: Gitignore,
    above: Rules,
    /// Patterns here and above.
    patterns: usize,
}

impl Rules {
    /// Returns how many patterns one entry is matched against at most.
    pub(super) fn patterns(&self) -> usize {
        self.0.as_ref().map_or(0, |level| level.patterns)
    }

    /// Returns whether the entry `real` is ignored; the nearest matching file decides.
    pub(super) fn ignore(&self, real: &Path, is_directory: bool) -> bool {
        let mut rules = self;
        while let Some(level) = &rules.0 {
            if let Ok(relative) = real.strip_prefix(&level.base) {
                match level.matcher.matched(relative, is_directory) {
                    Match::Ignore(_) => return true,
                    Match::Whitelist(_) => return false,
                    Match::None => {}
                }
            }
            rules = &level.above;
        }
        false
    }

    fn with(&self, base: &Path, matcher: Option<Gitignore>) -> Self {
        match matcher {
            Some(matcher) => Self(Some(Arc::new(Level {
                base: base.to_path_buf(),
                patterns: matcher.len() + self.patterns(),
                matcher,
                above: self.clone(),
            }))),
            None => self.clone(),
        }
    }
}

/// Reads the ignore files of one walk within its byte bound.
pub(super) struct RuleReader<'a> {
    root: &'a Path,
    remaining: u64,
}

impl<'a> RuleReader<'a> {
    pub(super) const fn new(root: &'a Path) -> Self {
        Self {
            root,
            remaining: MAX_TOTAL_BYTES,
        }
    }

    /// The rules from the root down to the parent of `directory`.
    pub(super) fn above(&mut self, directory: &Path) -> Rules {
        let git = self.root.join(GIT_DIR);
        let info = git.join("info");
        // A linked worktree's `.git` is a file that points outside the root.
        let exclude = if is_real_directory(&git) && is_real_directory(&info) {
            self.read(&info.join("exclude"))
        } else {
            None
        };
        let mut rules = Rules::default().with(self.root, exclude);
        let mut parents: Vec<&Path> = directory
            .ancestors()
            .skip(1)
            .take_while(|parent| parent.starts_with(self.root))
            .collect();
        while let Some(parent) = parents.pop() {
            rules = self.enter(&rules, parent);
        }
        rules
    }

    /// Adds the ignore file of `directory` to the rules above it.
    pub(super) fn enter(&mut self, above: &Rules, directory: &Path) -> Rules {
        let matcher = self.read(&directory.join(IGNORE_FILE));
        above.with(directory, matcher)
    }

    /// Compiles a regular file; `None` when it is absent, unusable or has no rule.
    fn read(&mut self, file: &Path) -> Option<Gitignore> {
        // Like git, never follow a link: its target may lie outside the root.
        let metadata = fs::symlink_metadata(file).ok()?;
        let limit = MAX_FILE_BYTES.min(self.remaining);
        if !metadata.is_file() || metadata.len() > limit {
            return None;
        }
        let mut bytes = Vec::new();
        File::open(file)
            .ok()?
            .take(limit)
            .read_to_end(&mut bytes)
            .ok()?;
        self.remaining = self.remaining.saturating_sub(bytes.len() as u64);
        compile(&bytes)
    }
}

/// Builds a matcher from the lines that parse.
fn compile(bytes: &[u8]) -> Option<Gitignore> {
    let mut builder = GitignoreBuilder::new("");
    for line in bytes
        .strip_prefix(BOM)
        .unwrap_or(bytes)
        .split(|b| *b == b'\n')
    {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if let Ok(line) = std::str::from_utf8(line) {
            // An invalid pattern adds nothing; the other lines still count.
            let _added = builder.add_line(None, line);
        }
    }
    builder.build().ok().filter(|matcher| !matcher.is_empty())
}

fn is_real_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}
