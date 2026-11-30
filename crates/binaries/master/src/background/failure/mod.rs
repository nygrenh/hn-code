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

/// The last `tau-master: …` line written after `mark`, without its kind suffix.
fn last_error(mark: &LogMark, log: &Path) -> Option<String> {
    let mut file = std::fs::File::open(log).ok()?;
    file.seek(SeekFrom::Start(mark.0)).ok()?;
    let mut text = String::new();
    file.take(MAX_TAIL).read_to_string(&mut text).ok()?;
    let line = text
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix("tau-master: "))?;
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
        std::fs::write(&log, "tau-master: old failure (config)\n").unwrap();
        let mark = LogMark::new(&log);
        std::fs::write(
            &log,
            "tau-master: old failure (config)\nINFO x\ntau-master: cannot listen on 127.0.0.1:9 (endpoint)\n",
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
}
