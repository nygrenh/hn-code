//! Safe platform process configuration for an intentionally independent daemon.
#![expect(
    unused_imports,
    reason = "every implementation module imports the crate prelude"
)]
use crate::prelude::*;

use std::process::Command;

#[cfg(unix)]
pub(super) fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // A private process group excludes the daemon from the launcher's terminal signals.
    // All terminal streams are redirected before spawn.
    command.process_group(0);
}

#[cfg(windows)]
pub(super) fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
}
