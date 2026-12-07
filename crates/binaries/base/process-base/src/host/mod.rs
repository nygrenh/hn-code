//! The machine's host name, the default name a device pairs under.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

/// The host name from the operating system, trimmed; `None` when it cannot be told.
///
/// Reads the kernel's name rather than `HOSTNAME`, which shells often do not export.
/// Blocks briefly: where no name file is readable it runs `hostname`.
///
/// # Panics
///
/// Does not intentionally panic.
#[must_use]
pub fn host_name() -> Option<String> {
    let windows = std::env::var("COMPUTERNAME").ok().filter(|_| cfg!(windows));
    windows
        .or_else(|| {
            ["/proc/sys/kernel/hostname", "/etc/hostname"]
                .iter()
                .find_map(|path| std::fs::read_to_string(path).ok())
                .filter(|name| !name.trim().is_empty())
        })
        .or_else(|| {
            let output = std::process::Command::new("hostname").output().ok()?;
            output
                .status
                .success()
                .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
        })
        .or_else(|| std::env::var("HOSTNAME").ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}
