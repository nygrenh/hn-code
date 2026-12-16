//! The only request data the logo ever shows: a sanitised program or file name.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::fmt;

/// A basename safe to print on a shared screen.
#[derive(Clone, Eq, PartialEq)]
pub struct Object(String);

impl Object {
    /// Longest program name shown.
    const PROGRAM_MAX: usize = 8;
    /// Longest file name kept; longer ones are truncated to fit anyway.
    const FILE_MAX: usize = 64;

    /// The program a command line starts, without its path or arguments.
    ///
    /// `None` for an assignment, a quoted or odd word, or a long name.
    pub fn program(command: &str) -> Option<Self> {
        let first = command.split_whitespace().next()?;
        Self::basename(first, Self::PROGRAM_MAX)
    }

    /// The name of the file at `path`.
    pub fn file(path: &str) -> Option<Self> {
        Self::basename(path, Self::FILE_MAX)
    }

    /// A tool's own name.
    pub fn tool(name: &str) -> Option<Self> {
        Self::basename(name, Self::PROGRAM_MAX)
    }

    fn basename(path: &str, max: usize) -> Option<Self> {
        let name = path.rsplit(['/', '\\']).next()?;
        let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+');
        let safe = !name.is_empty()
            && name.len() <= max
            && !name.starts_with('-')
            && name.chars().any(|c| c.is_ascii_alphanumeric())
            && name.chars().all(allowed)
            // A directory in front must not smuggle in an assignment or a quote.
            && !path.contains(['=', '"', '\'', ' ', '?', '&']);
        safe.then(|| Self(name.to_owned()))
    }

    /// The name itself.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// `stem…ext`, keeping both ends so it cannot read as another file.
    pub(crate) fn truncated(&self, max: usize) -> Option<String> {
        let (stem, extension) = self.0.rsplit_once('.')?;
        let kept = max.checked_sub(extension.len() + 1)?;
        if kept < 3 || kept >= stem.len() {
            return None;
        }
        Some(format!("{}…{extension}", stem.get(..kept)?))
    }
}

impl fmt::Debug for Object {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("Object").field(&self.0).finish()
    }
}
