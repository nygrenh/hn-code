//! Setup as the window's content.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::Permission;
use iced::Element;

use crate::app::{App, Message};
use crate::ui::Ctx;

use super::view::{Props, Stage, view};

impl App {
    pub(crate) fn setup_screen(&self, ctx: Ctx) -> Element<'_, Message> {
        let setup = &self.setup;
        let master = setup.master;
        let ready = master.is_some_and(|id| self.profile_master_ready(Some(id)));
        let stage = match master {
            Some(_) => Stage::Ready {
                block: setup.blocked(ready),
            },
            None => Stage::Waiting(
                self.connection
                    .masters
                    .first()
                    .map(|entry| entry.label.as_str()),
                self.setup_starting_here(),
            ),
        };
        let commands_unasked = master
            .and_then(|id| self.session_defaults(id))
            .is_none_or(|defaults| defaults.run_commands == Permission::Allow);
        view(
            ctx,
            &Props {
                setup,
                stage,
                here: master.is_some_and(|id| self.master_is_local(id)),
                commands_unasked,
            },
        )
    }
}
