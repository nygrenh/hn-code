//! What happened, read from two states and the cues between them.
use crate::prelude::*;

use crate::state::{Activity, Link, State, Trust};

use super::{Cue, Event, Toggle};

/// The most urgent thing that happened between `previous` and `next`.
pub(crate) fn derive(previous: &State, next: &State, cues: &[Cue]) -> Option<Event> {
    let answer = cues.iter().find_map(|cue| {
        if let Cue::Answered(answer) = cue {
            Some(*answer)
        } else {
            None
        }
    });
    let by_user = |toggle| cues.contains(&Cue::ByUser(toggle));
    let asked = match (&previous.pending, &next.pending) {
        (None, Some(_)) => Some(Event::Asked),
        (Some(old), Some(new)) if old.key != new.key => Some(Event::AskedNext(answer)),
        (Some(_), None) => answer.map(Event::Answered),
        (Some(_), Some(_)) | (None, None) => None,
    };
    let link = match (previous.link, next.link) {
        (Link::Up, Link::Down) if cues.contains(&Cue::MasterStopped) => Some(Event::MasterStopped),
        (Link::Up, Link::Down) => Some(Event::Disconnected),
        (Link::Down, Link::Up) => Some(Event::Reconnected),
        (Link::Up, Link::Up) | (Link::Down, Link::Down) => None,
    };
    let trust = match (previous.trust, next.trust) {
        (Trust::Ask, Trust::Root) if by_user(Toggle::Trust) => Some(Event::EnteredRoot),
        (Trust::Root, Trust::Ask) if by_user(Toggle::Trust) => Some(Event::LeftRoot),
        (Trust::Ask, Trust::Root)
        | (Trust::Root, Trust::Ask)
        | (Trust::Ask, Trust::Ask)
        | (Trust::Root, Trust::Root) => None,
    };
    let mode = (previous.mode != next.mode && by_user(Toggle::Mode)).then_some(Event::ChangedMode);
    let activity = match (previous.activity, next.activity) {
        (Activity::Idle, Activity::Working) => Some(Event::WorkStarted),
        (Activity::Working, Activity::Idle) => Some(Event::WorkFinished),
        (Activity::Idle, Activity::Idle) | (Activity::Working, Activity::Working) => None,
    };
    let cued = cues.iter().filter_map(|cue| match cue {
        Cue::Launched => Some(Event::Launched),
        Cue::Failed(reason) => Some(Event::Failed(*reason)),
        Cue::Interrupted => Some(Event::Interrupted),
        Cue::NewSession => Some(Event::NewSession),
        Cue::ThemeSwitched => Some(Event::ThemeSwitched),
        Cue::Answered(_) | Cue::ByUser(_) | Cue::MasterStopped => None,
    });
    // Ties go to the first listed.
    [link, asked]
        .into_iter()
        .flatten()
        .chain(cued)
        .chain([trust, mode, activity].into_iter().flatten())
        .reduce(|best, event| {
            if event.moment().priority() > best.moment().priority() {
                event
            } else {
                best
            }
        })
}
