//! Wizard navigation: steps, the discard question, retry and the done screen.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Instant;

use iced::Task;

use crate::app::{App, Message};
use crate::onboarding::Route;
use crate::wizard::{Effect, Nav, Submission};

use super::Step;

impl App {
    /// Applies a navigation key or button to the wizard.
    pub(crate) fn profiles_nav(&mut self, nav: Nav) -> Task<Message> {
        if matches!(nav, Nav::Discard) && self.layers.confirmation().is_some() {
            self.layers.set_confirmation(None);
        }

        let done = self
            .layers
            .profiles()
            .is_some_and(|f| matches!(f.flow.submission, Submission::Done));
        if done {
            return self.profile_done_nav(nav);
        }
        let blocked = self
            .layers
            .profiles()
            .and_then(|form| self.profile_blocked(form));
        let Some(form) = self.layers.profiles_mut() else {
            return Task::none();
        };
        if !form.wizard {
            return Task::none();
        }
        let before = form.current_step();
        let effect = form.flow.update(nav, blocked.as_deref());
        let task = match effect {
            Effect::ConfirmDiscard => {
                self.ask_discard();
                return Task::none();
            }
            Effect::Cancel => {
                self.profile_leave();
                return Task::none();
            }
            Effect::Submit => {
                self.profile_submit();
                Task::none()
            }
            Effect::Retry(index) => {
                self.profile_retry(index);
                Task::none()
            }
            Effect::Focus(forward) => crate::wizard::focus_step(forward),
            Effect::Moved => self.profile_entered(before),
            Effect::None | Effect::Finish => Task::none(),
        };
        if let Some(form) = self.layers.profiles_mut() {
            form.sync();
        }
        task
    }

    /// A step was entered: fills its defaults and starts what it shows.
    fn profile_entered(&mut self, before: Step) -> Task<Message> {
        let Some(form) = self.layers.profiles_mut() else {
            return Task::none();
        };
        match form.current_step() {
            Step::Name if !form.name_typed => form.name = form.derived_name(),
            Step::Model | Step::Routing
                if form.is_openrouter() && before != form.current_step() =>
            {
                form.search.schedule(Instant::now());
            }
            _ => {}
        }
        crate::wizard::focus_first()
    }

    fn profile_done_nav(&mut self, nav: Nav) -> Task<Message> {
        match nav {
            Nav::Primary => self.profile_finish(),
            Nav::Esc | Nav::Cancel | Nav::Back | Nav::Discard => {
                self.profile_leave();
                Task::none()
            }
            Nav::Next => crate::wizard::focus_step(true),
            Nav::Previous => crate::wizard::focus_step(false),
            _ => Task::none(),
        }
    }

    /// Whether a project or session wizard waits behind this page.
    pub(crate) fn profile_returns(&self) -> bool {
        self.layers.profile_returns_to_wizard()
    }

    /// The done screen's main action: a project for a new profile, else close.
    pub(crate) fn profile_finish(&mut self) -> Task<Message> {
        let created = self
            .layers
            .profiles()
            .filter(|f| f.fresh)
            .and_then(|f| f.editing.as_ref())
            .map(|e| e.original.id);
        let parent = self.layers.profile_parent();
        drop(self.layers.take_profiles());
        if let Some(parent) = parent {
            if let Some(profile) = created {
                self.finish_child(parent, crate::app::FlowResult::ProfileCreated(profile));
            }
            return crate::wizard::focus_first();
        }
        match created {
            Some(profile) => self.open_route(Route::Project(profile.master())),
            None => self.restore_layer_focus(),
        }
    }

    pub(crate) fn finish_child(
        &mut self,
        parent: crate::app::LayerId,
        result: crate::app::FlowResult,
    ) {
        match result {
            crate::app::FlowResult::ProfileCreated(profile) => {
                let choice = self
                    .catalog
                    .offers
                    .get(&profile.master())
                    .and_then(|offers| offers.profiles.iter().find(|row| row.id == profile))
                    .map(crate::projects::wizard::choice_of);
                if let Some(wizard) = self
                    .layers
                    .wizard_at(parent)
                    .filter(|w| w.master == Some(profile.master()))
                {
                    wizard.profile = choice;
                }
            }
        }
    }
}
