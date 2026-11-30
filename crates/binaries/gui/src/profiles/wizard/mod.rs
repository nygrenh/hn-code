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
    /// Whether keys drive the profile wizard right now.
    pub(crate) fn profile_wizard_active(&self) -> bool {
        self.profiles.as_ref().is_some_and(|f| f.wizard)
    }

    /// Applies a navigation key or button to the wizard.
    pub(crate) fn profiles_nav(&mut self, nav: Nav) -> Task<Message> {
        let done = self
            .profiles
            .as_ref()
            .is_some_and(|f| matches!(f.flow.submission, Submission::Done));
        if done {
            return self.profile_done_nav(nav);
        }
        let blocked = self
            .profiles
            .as_ref()
            .and_then(|form| self.profile_blocked(form));
        let Some(form) = &mut self.profiles else {
            return Task::none();
        };
        if !form.wizard {
            return Task::none();
        }
        let before = form.current_step();
        let effect = form.flow.update(nav, blocked.as_deref());
        let task = match effect {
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
        if let Some(form) = &mut self.profiles {
            form.sync();
        }
        task
    }

    /// A step was entered: fills its defaults and starts what it shows.
    fn profile_entered(&mut self, before: Step) -> Task<Message> {
        let Some(form) = &mut self.profiles else {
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
        self.catalog.wizard.as_ref().is_some_and(|w| w.away)
    }

    /// The done screen's main action: a project for a new profile, else close.
    pub(crate) fn profile_finish(&mut self) -> Task<Message> {
        let created = self
            .profiles
            .as_ref()
            .filter(|f| f.fresh)
            .and_then(|f| f.editing.as_ref())
            .map(|e| e.original.id.master());
        self.profiles = None;
        if self.profile_returns() {
            return Task::none();
        }
        match created {
            Some(master) => self.open_route(Route::Project(master)),
            None => Task::none(),
        }
    }
}
