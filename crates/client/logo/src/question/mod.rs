//! Approval questions in the words of `rm -i`, shrunk to fit.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::object::Object;
use crate::units::Cells;

/// Tells one approval from the next; the host picks the value.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ApprovalKey(pub u128);

/// What waits to be allowed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Action {
    /// Run a command.
    Run(Option<Object>),
    /// Change part of a file.
    Edit(Option<Object>),
    /// Write a whole file.
    Write(Option<Object>),
    /// Use some other tool.
    Tool(Option<Object>),
    /// Anything else.
    Other,
}

/// An approval waiting for an answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Pending {
    /// Which approval.
    pub key: ApprovalKey,
    /// What it would do.
    pub action: Action,
}

/// Which wording of a question; fixed while it waits.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Phrasing(pub u8);

/// A question as worded for one approval.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Question {
    /// What it asks about.
    pub action: Action,
    /// Its wording.
    pub phrasing: Phrasing,
}

/// The wordings of one action: around the object, and alone.
struct Wordings {
    around: &'static [(&'static str, &'static str)],
    generic: &'static str,
    bare: &'static str,
}

const RUN: Wordings = Wordings {
    around: &[("run ", "?"), ("run ", " now?"), ("", ": run?")],
    generic: "command",
    bare: "run?",
};
const EDIT: Wordings = Wordings {
    around: &[("overwrite ", "?"), ("edit ", "?"), ("change ", "?")],
    generic: "file",
    bare: "edit?",
};
const WRITE: Wordings = Wordings {
    around: &[("write ", "?"), ("overwrite ", "?")],
    generic: "file",
    bare: "write?",
};
const TOOL: Wordings = Wordings {
    around: &[("use ", "?"), ("allow ", "?")],
    generic: "tool",
    bare: "allow?",
};
const OTHER: [&str; 2] = ["continue?", "proceed?"];

impl Question {
    /// Cells taken by ` [y/N]` and the cursor.
    pub(crate) const HINT_CELLS: u16 = 7;

    fn wordings(&self) -> Option<(&'static Wordings, Option<&Object>)> {
        match &self.action {
            Action::Run(object) => Some((&RUN, object.as_ref())),
            Action::Edit(object) => Some((&EDIT, object.as_ref())),
            Action::Write(object) => Some((&WRITE, object.as_ref())),
            Action::Tool(object) => Some((&TOOL, object.as_ref())),
            Action::Other => None,
        }
    }

    /// The question beside `[y/N]` in `cells`, from the picked wording down to the bare verb.
    pub fn text(&self, cells: Cells) -> String {
        let budget = usize::from(cells.get().saturating_sub(Self::HINT_CELLS));
        let fits = |text: &str| text.chars().count() <= budget;
        let Some((wordings, object)) = self.wordings() else {
            let picked = OTHER.iter().cycle().nth(usize::from(self.phrasing.0));
            return picked
                .filter(|text| fits(text))
                .unwrap_or(&"ok?")
                .to_string();
        };
        let count = wordings.around.len();
        let ordered = wordings
            .around
            .iter()
            .cycle()
            .skip(usize::from(self.phrasing.0) % count.max(1))
            .take(count);
        for (before, after) in ordered {
            let word = |middle: &str| format!("{before}{middle}{after}");
            if let Some(object) = object {
                let full = word(object.as_str());
                if fits(&full) {
                    return full;
                }
                let room = budget.saturating_sub(before.len() + after.len());
                if let Some(cut) = object.truncated(room) {
                    return word(&cut);
                }
            }
            let generic = word(wordings.generic);
            if fits(&generic) {
                return generic;
            }
        }
        wordings.bare.to_owned()
    }
}
