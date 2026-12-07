//! Why a background master exited: the last error it wrote to the log.
#![expect(
    unused_imports,
    reason = "every implementation module imports the crate prelude"
)]
use crate::prelude::*;

use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
};

/// Most of the log read back.
const MAX_TAIL: u64 = 16 * 1024;

/// The log length before the master was spawned.
#[derive(Clone, Copy, Debug)]
pub(super) struct LogMark(u64);

impl LogMark {
    pub(super) fn new(log: &Path) -> Self {
        Self(std::fs::metadata(log).map_or(0, |metadata| metadata.len()))
    }
}

/// The message for a master that exited during startup.
pub(super) fn exited(mark: &LogMark, log: &Path) -> String {
    let cause = last_error(mark, log).map_or_else(String::new, |cause| format!(": {cause}"));
    format!(
        "the master exited during startup{cause}; see {}",
        log.display()
    )
}

/// The last `hn-code-master: …` line written after `mark`, without its kind suffix.
fn last_error(mark: &LogMark, log: &Path) -> Option<String> {
    let mut file = std::fs::File::open(log).ok()?;
    // The newest lines matter: debug logging can exceed the window before the error.
    let end = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(mark.0.max(end.saturating_sub(MAX_TAIL))))
        .ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let line = text
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix("hn-code-master: "))?;
    let message = match line.rsplit_once(" (") {
        Some((message, kind)) if kind.ends_with(')') => message,
        _ => line,
    };
    Some(message.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_the_last_error_written_after_the_mark() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("master.log");
        std::fs::write(&log, "hn-code-master: old failure (config)\n").unwrap();
        let mark = LogMark::new(&log);
        std::fs::write(
            &log,
            "hn-code-master: old failure (config)\nINFO x\nhn-code-master: cannot listen on 127.0.0.1:9 (endpoint)\n",
        )
        .unwrap();
        let message = exited(&mark, &log);
        assert!(
            message.contains("cannot listen on 127.0.0.1:9;"),
            "{message}"
        );
        assert!(
            !message.contains("(endpoint)") && !message.contains("old failure"),
            "{message}"
        );
        assert!(message.contains("master.log"), "{message}");
    }

    #[test]
    fn names_only_the_log_without_a_recorded_error() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("master.log");
        let message = exited(&LogMark::new(&log), &log);
        assert!(
            message.starts_with("the master exited during startup; see "),
            "{message}"
        );
    }

    #[test]
    fn finds_the_error_behind_a_long_debug_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("master.log");
        let mark = LogMark::new(&log);
        let noise = "DEBUG filler line\n".repeat(5_000);
        std::fs::write(&log, format!("{noise}hn-code-master: boom (config)\n")).unwrap();
        assert!(exited(&mark, &log).contains(": boom;"));
    }
}
