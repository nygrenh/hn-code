//! Fixtures and a text rendering of frames.
use crate::prelude::*;

use crate::{
    Action, Activity, ApprovalKey, Cells, CursorShape, Day, Failure, Frame, Link, Memory, Mode,
    Motion, Now, Object, Pending, Seed, Stamp, State, Tick, Timeline, Trust,
};

/// The frame as the mockup draws it; a covered character is bracketed.
pub(super) fn show(frame: &Frame) -> String {
    let mut chars: Vec<String> = frame.plain().chars().map(String::from).collect();
    if let Some(cursor) = frame.cursor {
        let at = usize::from(cursor.column);
        match chars.get_mut(at) {
            Some(covered) => *covered = format!("[{covered}]"),
            None => chars.push(
                match cursor.shape {
                    CursorShape::Block => "█",
                    CursorShape::Blinking => "▒",
                    CursorShape::Hollow => "▯",
                    CursorShape::Underline => "_",
                }
                .to_owned(),
            ),
        }
    }
    chars.concat()
}

/// The distinct frames of a sequence in order, landing included.
pub(super) fn story(timeline: &Timeline) -> Vec<String> {
    let mut story: Vec<String> = timeline.frames().map(|(_, f, _)| show(f)).collect();
    story.push(show(timeline.landing()));
    story.dedup();
    story
}

pub(super) fn pending(key: u128, action: Action) -> Pending {
    Pending {
        key: ApprovalKey(key),
        action,
    }
}

fn actions() -> Vec<Action> {
    let file = Object::file("src/very_long_settings_name.rs");
    let program = Object::program("cargo test --all");
    vec![
        Action::Run(program.clone()),
        Action::Run(None),
        Action::Edit(file.clone()),
        Action::Edit(Object::file("main.rs")),
        Action::Edit(None),
        Action::Write(file),
        Action::Write(None),
        Action::Tool(program),
        Action::Tool(None),
        Action::Other,
    ]
}

/// Every state there is.
pub(super) fn states() -> Vec<State> {
    let mut pendings = vec![None];
    pendings.extend(actions().into_iter().map(|a| Some(pending(1, a))));
    let mut states = Vec::new();
    for link in [Link::Up, Link::Down] {
        for trust in [Trust::Ask, Trust::Root] {
            for mode in [Mode::Agent, Mode::Plan, Mode::ReadOnly] {
                for pending in &pendings {
                    for failure in [Failure::Clear, Failure::Unseen] {
                        for activity in [Activity::Idle, Activity::Working] {
                            states.push(State {
                                link,
                                trust,
                                mode,
                                pending: pending.clone(),
                                failure,
                                activity,
                            });
                        }
                    }
                }
            }
        }
    }
    states
}

/// The widths the design is checked at.
pub(super) const WIDTHS: [Cells; 3] = [Cells::new(22), Cells::new(20), Cells::new(16)];

/// Clocks `secs` after an arbitrary start.
pub(super) fn at(secs: u64) -> Now {
    Now {
        tick: Tick::new(Duration::from_secs(secs)),
        stamp: Stamp::new(1_800_000_000 + secs),
        day: Day::new(i64::try_from(secs / 86_400).unwrap()),
    }
}

pub(super) fn memory(seed: u64) -> Memory {
    Memory {
        seed: Seed(seed),
        ..Memory::default()
    }
}

pub(super) const FULL: Motion = Motion::Full;
