//! Yes/no question with a default.
use crate::prelude::*;

use super::Flow;

/// A yes/no choice; Enter accepts the highlighted side, which starts on the default.
#[derive(Clone, Copy, Debug)]
pub struct Confirm {
    yes: bool,
    default: bool,
}

impl Confirm {
    /// A question whose default answer is `default`.
    pub const fn new(default: bool) -> Self {
        Self {
            yes: default,
            default,
        }
    }

    pub(crate) const fn yes(&self) -> bool {
        self.yes
    }

    pub(crate) const fn default_yes(&self) -> bool {
        self.default
    }

    pub(crate) const fn answer(&self) -> Answer {
        Answer::Bool(self.yes)
    }

    pub(crate) fn summary(&self) -> String {
        if self.yes { "Yes" } else { "No" }.to_owned()
    }

    pub(crate) fn key(&mut self, key: Key) -> Flow {
        match key {
            Key::Char('y' | 'Y') => self.yes = true,
            Key::Char('n' | 'N') => self.yes = false,
            Key::Left | Key::Right | Key::Tab | Key::Char('h' | 'l') => self.yes = !self.yes,
            Key::Enter => return Flow::Submit,
            _ => {}
        }
        Flow::Stay
    }
}
