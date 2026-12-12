//! Creation paths scoped to the selected setup master.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;
use iced::Task;

use crate::app::{App, Message};
use crate::projects::wizard::Kind;

use super::Step;

impl App {
    pub(super) fn open_setup_route(&mut self, step: Step, master: MasterId) -> Task<Message> {
        match step {
            Step::Model => self.profile_wizard_open(Some(master)),
            Step::Project => self.add_project_open(Some(master)),
            Step::Session => self.wizard_open(Kind::Session, Some(master)),
            Step::Master | Step::Device => Task::none(),
        }
    }
}
