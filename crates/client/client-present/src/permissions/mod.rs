//! Wording for what a session may do without asking, and for the saved defaults.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::view::{Mode, Permission, SessionDefaults, SessionPermissions};

use crate::Wording;

/// An action a permission covers. Reads are not one: they never ask.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    /// Changing files in the project folder.
    Edit,
    /// Running a command.
    RunCommands,
}

/// What a mode lets the assistant do. Only "Do the work" consults `allowed`, what the
/// session may do without asking; `None` when that is not known.
pub fn mode_effect(mode: Mode, allowed: Option<SessionPermissions>) -> Wording {
    match mode {
        Mode::Ask => Wording::label("Answer questions").with_detail(
            "Reads your project and answers. It never edits files or runs commands, whatever the permissions say.",
        ),
        Mode::Plan => Wording::label("Plan first").with_detail(
            "Reads your project and proposes a plan. It never edits files or runs commands, whatever the permissions say.",
        ),
        Mode::Agent => Wording::label("Do the work").with_detail(match allowed {
            None => "Reads, edits files and runs commands. Each edit and command asks first unless the permissions allow it.",
            Some(now) => match (now.edit, now.run_commands) {
                (Permission::Allow, Permission::Allow) => {
                    "Reads, edits files and runs commands. Edits and commands are allowed without asking."
                }
                (Permission::Allow, _) => {
                    "Reads, edits files and runs commands. Edits are allowed without asking; each command asks first."
                }
                (_, Permission::Allow) => {
                    "Reads, edits files and runs commands. Commands are allowed without asking; each edit asks first."
                }
                _ => "Reads, edits files and runs commands. Each edit and command asks first.",
            },
        }),
        Mode::Unknown(_) => Wording::label("Unknown mode")
            .with_detail("Another way of working this master offers."),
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
        mode_effect(defaults.mode, Some(defaults.permissions())),
        reads_always_allowed(),
        permission(Action::Edit, defaults.edit),
        permission(Action::RunCommands, defaults.run_commands),
    ]
}

/// The composer chip: what the session may do without asking, in one line.
pub fn session_permissions_chip(now: SessionPermissions) -> Wording {
    let label = match (now.edit, now.run_commands) {
        (Permission::Allow, Permission::Allow) => "Edits and commands allowed",
        (Permission::Allow, _) => "Edits allowed, commands ask",
        (_, Permission::Allow) => "Commands allowed, edits ask",
        _ if now.other_rules => "Some actions allowed",
        _ => "Asks before changes",
    };
    let wording = Wording::label(label);
    if now.run_commands == Permission::Allow {
        wording.with_detail(commands_unsandboxed_text())
    } else {
        wording
    }
}

/// Heading of what a session may do without asking, as it stands.
pub const fn session_permissions_now() -> Wording {
    Wording::label("Allowed without asking right now")
}

/// What a session may do without asking, one line per thing.
pub fn session_permissions_lines(now: SessionPermissions) -> Vec<Wording> {
    let mut lines = vec![
        reads_always_allowed(),
        permission(Action::Edit, now.edit),
        permission(Action::RunCommands, now.run_commands),
    ];
    if now.other_rules {
        lines.push(Wording::label("Some narrower actions are allowed too"));
    }
    lines
}

/// Title of the choice that adds nothing, when the session already has rules.
pub const fn add_nothing(has_rules: bool) -> &'static str {
    if has_rules {
        "Don't add anything"
    } else {
        "Ask me first"
    }
}

/// Where the defaults apply.
pub fn defaults_scope() -> Wording {
    Wording::label("Saved on the master for every device")
        .with_detail("They apply to new sessions only; sessions that already exist keep their own.")
}

/// The defaults screen.
pub fn defaults_title() -> Wording {
    Wording::label("Session defaults").with_detail("What every new session starts with.")
}

/// Heading of the mode choice on the defaults screen.
pub const fn defaults_mode_heading() -> Wording {
    Wording::label("How it works")
}

/// Heading of the permission choices on the defaults screen.
pub const fn defaults_permissions_heading() -> Wording {
    Wording::label("Without asking")
}

/// Heading of the model choice on the defaults screen.
pub const fn defaults_model_heading() -> Wording {
    Wording::label("Model")
}

/// The defaults are being read.
pub const fn reading_defaults() -> Wording {
    Wording::label("Reading your defaults")
}

/// Opens the defaults screen from a warning.
pub const fn change_defaults() -> Wording {
    Wording::label("Change this")
}

const fn commands_unsandboxed_text() -> &'static str {
    "A command can do anything your account can, including outside the project folder. hn-code does not sandbox it."
}
