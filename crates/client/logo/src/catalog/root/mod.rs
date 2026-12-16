//! Root entry: method by word, so only combinations that make sense can be written.
use crate::prelude::*;

use crate::cadence::Pace;
use crate::rng::Rng;
use crate::step::{Flourish, Step};
use crate::text::OutputLine;

/// How root mode was entered, which decides how it is left.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Family {
    /// A command ahead of the name: `exit`.
    Command,
    /// A login shell: `logout`.
    Login,
}

impl Family {
    /// A stable name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::Login => "login",
        }
    }
}

/// A one-word command that can be typed ahead of the name.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Prefix {
    Sudo,
}

/// A command that opens a new shell, so it needs a fresh line.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Login {
    SudoI,
    Su,
}

impl Prefix {
    /// The word as typed, and a slip of it with what fixes the slip after the first letter.
    const fn words(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Sudo => ("sudo ", "sduo ", "udo "),
        }
    }
}

impl Login {
    const fn word(self) -> (&'static str, Duration) {
        match self {
            Self::SudoI => ("sudo -i", Duration::ZERO),
            // Where the password would be asked; nothing is printed.
            Self::Su => ("su -", ms(600)),
        }
    }
}

/// The accents a landing draws from, weighted.
const FLOURISHES: [(Flourish, u64); 3] = [
    (Flourish::Plain, 50),
    (Flourish::Bell, 15),
    (Flourish::Stamp, 10),
];

#[derive(Clone, Copy, Debug)]
pub(crate) enum Route {
    /// Ctrl-A, then the word.
    Front(Prefix),
    /// The same with a slip and its correction.
    Typo(Prefix),
    /// A new line for a login shell.
    Fresh(Login),
    /// The first time ever.
    Lecture(Prefix),
    /// The refusal that is not one.
    Incident(Prefix),
}

impl Route {
    pub(crate) const fn family(self) -> Family {
        match self {
            Self::Front(_) | Self::Typo(_) | Self::Lecture(_) | Self::Incident(_) => {
                Family::Command
            }
            Self::Fresh(_) => Family::Login,
        }
    }

    /// The steps up to where the `#` lands.
    pub(crate) fn script(self, rng: &mut Rng) -> Vec<Step> {
        let front = |prefix: Prefix| {
            vec![
                Step::Home,
                Step::Wait(ms(180)),
                Step::Front(prefix.words().0, Pace::Fast),
                Step::Wait(Pace::Fast.enter()),
                Step::Feed,
            ]
        };
        let mut steps = match self {
            Self::Front(prefix) => front(prefix),
            Self::Typo(prefix) => {
                let (_, slip, fix) = prefix.words();
                vec![
                    Step::Home,
                    Step::Wait(ms(180)),
                    Step::Front(slip, Pace::Fast),
                    Step::Wait(ms(60)),
                    Step::EraseFront(1),
                    Step::Front(fix, Pace::Calm),
                    Step::Wait(Pace::Fast.enter()),
                    Step::Feed,
                ]
            }
            Self::Fresh(login) => {
                let (word, hesitation) = login.word();
                vec![
                    Step::Feed,
                    Step::Type(word, Pace::Fast),
                    Step::Wait(Pace::Fast.enter().saturating_add(hesitation)),
                    Step::Feed,
                ]
            }
            Self::Lecture(prefix) => {
                let mut steps = front(prefix);
                steps.extend([Step::Print(OutputLine::GREAT_POWER, ms(900)), Step::Feed]);
                return steps;
            }
            Self::Incident(prefix) => {
                let mut steps = front(prefix);
                steps.extend([
                    Step::Print(OutputLine::NOT_IN_SUDOERS, ms(750)),
                    Step::Feed,
                    Step::Print(OutputLine::INCIDENT, ms(600)),
                    Step::Feed,
                    Step::Print(OutputLine::REPORTED, ms(950)),
                    Step::Feed,
                ]);
                return steps;
            }
        };
        if let Some((flourish, _)) = rng.weighted(&FLOURISHES, |(_, weight)| *weight) {
            steps.push(Step::Land(*flourish));
        }
        steps
    }
}
