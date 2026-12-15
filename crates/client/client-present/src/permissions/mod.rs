//! Wording for what a session may do without asking, and for the saved defaults.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::view::{Mode, Permission, SessionDefaults};

use crate::Wording;

/// An action a permission covers. Reads are not one: they never ask.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    /// Changing files in the project folder.
    Edit,
    /// Running a command.
    RunCommands,
}

/// What a mode lets the assistant do. Only "Do the work" consults the permissions.
pub fn mode_effect(mode: Mode) -> Wording {
    match mode {
        Mode::Ask => Wording::label("Answer questions").with_detail(
            "Reads your project and answers. It never edits files or runs commands, whatever the permissions say.",
        ),
        Mode::Plan => Wording::label("Plan first").with_detail(
            "Reads your project and proposes a plan. It never edits files or runs commands, whatever the permissions say.",
        ),
        Mode::Agent => Wording::label("Do the work").with_detail(
            "Reads, edits files and runs commands. Each edit and command asks first unless the permissions allow it.",
        ),
        Mode::Unknown(_) => Wording::label("Unknown mode"),
    }
}

/// One permission as a choice: the action and what happens.
pub fn permission(action: Action, permission: Permission) -> Wording {
    match (action, permission) {
        (Action::Edit, Permission::Allow) => Wording::label("Edit files without asking"),
        (Action::Edit, Permission::Ask | Permission::Unknown(_)) => {
            Wording::label("Ask before editing files")
        }
        (Action::RunCommands, Permission::Allow) => {
            Wording::label("Run commands without asking").with_detail(commands_unsandboxed_text())
        }
        (Action::RunCommands, Permission::Ask | Permission::Unknown(_)) => {
            Wording::label("Ask before running commands")
        }
    }
}

/// Reading project files, which never asks.
pub fn reads_always_allowed() -> Wording {
    Wording::label("Read project files without asking")
        .with_detail("Reading is always allowed in every mode.")
}

/// The plain statement shown wherever commands may run without asking.
pub fn commands_not_sandboxed() -> Wording {
    Wording::label("Commands are not sandboxed").with_detail(commands_unsandboxed_text())
}

/// The saved defaults, one line per thing: mode, reading, editing and commands.
pub fn defaults_summary(defaults: &SessionDefaults) -> Vec<Wording> {
    vec![
        mode_effect(defaults.mode),
        reads_always_allowed(),
        permission(Action::Edit, defaults.edit),
        permission(Action::RunCommands, defaults.run_commands),
    ]
}

/// Where the defaults apply.
pub fn defaults_scope() -> Wording {
    Wording::label("Saved on the master for every device")
        .with_detail("They apply to new sessions only; sessions that already exist keep their own.")
}

const fn commands_unsandboxed_text() -> &'static str {
    "A command can do anything your account can, including outside the project folder. hn-code does not sandbox it."
}
