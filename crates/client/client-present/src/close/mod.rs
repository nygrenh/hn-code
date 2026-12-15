//! What closing the window would lose, in plain words.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;
use crate::plural;

/// Changes not known to be saved, by why.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Unsaved {
    /// Kept only in this window.
    pub memory_only: u64,
    /// Waiting to be written to disk.
    pub awaiting_write: u64,
    /// Nowhere to save them right now.
    pub unavailable: u64,
    /// The save failed.
    pub failed: u64,
}

/// Why the warning is shown.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseLead {
    /// Closing as normal.
    Plain,
    /// The window layout could not be saved either.
    SaveFailed,
    /// The check for unsaved changes could not finish.
    CheckFailed,
}

impl Unsaved {
    /// How many changes would be lost.
    pub const fn total(self) -> u64 {
        self.memory_only + self.awaiting_write + self.unavailable + self.failed
    }
}

/// A sentence naming what would be lost if the window closed now.
pub fn unsaved_changes(unsaved: Unsaved, lead: CloseLead) -> String {
    let parts: Vec<String> = [
        (unsaved.memory_only, "only in this window"),
        (unsaved.awaiting_write, "still being saved"),
        (unsaved.unavailable, "with nowhere to save them"),
        (unsaved.failed, "that could not be saved"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, why)| format!("{count} {why}"))
    .collect();
    let lost = format!(
        "{} would be lost if you close now: {}.",
        plural(unsaved.total(), "change", "changes"),
        parts.join(", ")
    );
    match lead {
        CloseLead::Plain => lost,
        CloseLead::SaveFailed => format!(
            "The window layout could not be saved either. {lost} Keep the window open or close anyway."
        ),
        CloseLead::CheckFailed => {
            format!("The check could not finish, so newer changes may be missing. {lost}")
        }
    }
}

/// What a change that is not yet confirmed means for the person using it.
pub const UNSAVED_ROW: &str =
    "Not saved yet: lost if you close hn-code before the master confirms it";
