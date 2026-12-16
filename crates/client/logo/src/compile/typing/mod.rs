//! Typing and erasing, one keystroke per frame.
use crate::prelude::*;

use crate::cadence::{self, Pace};
use crate::line::{AskLine, Line, Reply};

use super::Compiler;

/// Machine output: an even pace, never human jitter.
const MACHINE: Duration = ms(30);

impl Compiler<'_> {
    pub(super) fn type_name(&mut self, text: &str, pace: Pace) {
        for (wait, key) in self.pace_delays(text, pace) {
            self.record(wait, None);
            self.prompt(|p| p.name.push(key));
        }
    }

    pub(super) fn type_front(&mut self, text: &str, pace: Pace) {
        for (wait, key) in self.pace_delays(text, pace) {
            self.record(wait, None);
            self.prompt(|p| p.front.push(key));
        }
    }

    pub(super) fn type_flag(&mut self, pace: Pace) {
        let Line::Prompt(landing) = Line::resting(self.to, self.cells) else {
            return;
        };
        let lead = cadence::delays(" ", pace, self.rng);
        for wait in lead {
            self.record(wait, None);
        }
        for (wait, key) in self.pace_delays(&landing.flag, pace) {
            self.record(wait, None);
            self.prompt(|p| p.flag.push(key));
        }
    }

    pub(super) fn erase_flag(&mut self) {
        let Line::Prompt(prompt) = &self.line else {
            return;
        };
        for wait in cadence::erase(prompt.flag.len(), self.rng) {
            self.record(wait, None);
            self.prompt(|p| {
                p.flag.pop();
            });
        }
    }

    pub(super) fn erase_front(&mut self, keep: usize) {
        let Line::Prompt(prompt) = &self.line else {
            return;
        };
        let count = prompt.front.chars().count().saturating_sub(keep);
        for wait in cadence::erase(count, self.rng) {
            self.record(wait, None);
            self.prompt(|p| {
                p.front.pop();
            });
        }
    }

    pub(super) fn type_question(&mut self, asked: &AskLine) {
        let mut typed = AskLine {
            question: String::new(),
            reply: Reply::Dark,
        };
        for key in asked.question.chars() {
            self.line = Line::Ask(typed.clone());
            self.record(MACHINE, None);
            typed.question.push(key);
        }
        self.line = Line::Ask(asked.clone());
    }
}
