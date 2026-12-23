//! The shell `run_command` lines run in, and what policy may derive from them.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

/// Appends the text both shells share, naming the search commands it replaces.
macro_rules! describe_shell {
    ($intro:literal, $grep:literal, $find:literal) => {
        concat!(
            $intro,
            " `output` has stdout and stderr combined, complete unless `truncated`. \
             `timeout` is in seconds. When installed, prefer `rg` to `",
            $grep,
            "` and `fd` to `",
            $find,
            "`: they are faster and skip ignored and hidden files (`rg -uu` and `fd -u` \
             include those). `rg -c \"\"` counts lines per file; `fd -S +100k` finds large \
             files. If installed, use `ast-grep` for structural code search and rewrites (it \
             misses code inside Rust macros), and `uv run` for one-off Python scripts \
             with dependencies. The project's own tooling comes first."
        )
    };
}

const POSIX_DESCRIPTION: &str = describe_shell!(
    "Run a shell command with /bin/sh -c in the workspace root.",
    "grep",
    "find"
);
const CMD_DESCRIPTION: &str = describe_shell!(
    "Run a shell command with cmd.exe /D /S /C in the workspace root; use cmd syntax.",
    "findstr",
    "dir /s"
);

/// The shell the executor runs a command line in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Shell {
    /// `/bin/sh -c`.
    Posix,
    /// `cmd.exe /D /S /C`.
    Cmd,
}

impl Shell {
    /// The local executor's shell on this build's platform.
    pub(crate) const HOST: Self = if cfg!(windows) {
        Self::Cmd
    } else {
        Self::Posix
    };

    /// The model-facing tool description, naming this shell.
    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Posix => POSIX_DESCRIPTION,
            Self::Cmd => CMD_DESCRIPTION,
        }
    }

    /// The exact argv `command` runs, or `None` when it cannot be known.
    ///
    /// `cmd.exe` quoting and `%VAR%`/`^` expansion differ from POSIX rules, so a
    /// cmd line is always opaque and only rules matching any arguments apply.
    pub(crate) fn argv(self, command: &str) -> Option<Vec<String>> {
        match self {
            Self::Posix => simple_argv(command),
            Self::Cmd => None,
        }
    }
}

/// Splits `command` into words when no shell syntax could change what runs.
///
/// Only letters, digits, whitespace and `_-./=:,+@%` are accepted, so the
/// words are exactly the argv `/bin/sh` would run. Anything else is `None`.
fn simple_argv(command: &str) -> Option<Vec<String>> {
    let plain = command.chars().all(|character| {
        character.is_ascii_alphanumeric()
            || character == ' '
            || character == '\t'
            || matches!(
                character,
                '_' | '-' | '.' | '/' | '=' | ':' | ',' | '+' | '@' | '%'
            )
    });
    let words: Vec<String> = command.split_whitespace().map(str::to_owned).collect();
    // A leading `NAME=value` is an assignment, not the program.
    let assigns = words.first().is_some_and(|word| word.contains('='));
    (plain && !words.is_empty() && !assigns).then_some(words)
}
