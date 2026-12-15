//! Navigation for profile creation and edit keyboard shortcuts.
use crate::prelude::*;

use std::time::Instant;

use iced::Task;

use crate::app::{App, Message};
use crate::wizard::{Effect, Nav};

use super::{Picker, Step};

impl App {
    pub(crate) fn profiles_nav(&mut self, nav: Nav) -> Task<Message> {
        let Some(owner) = self
            .layers
            .profile_owner()
            .filter(|id| self.layers.focus_key() == Some(*id))
        else {
            return Task::none();
        };
        let Some(form) = self.layers.profiles() else {
            return Task::none();
        };
        match nav {
            Nav::Esc | Nav::Cancel => return self.cancel_form(owner),
            Nav::Discard => return Task::none(),
            Nav::Next => return crate::wizard::focus_step(true),
            Nav::Previous => return crate::wizard::focus_step(false),
            _ => {}
        }
        if form.editing_form() {
            return if nav == Nav::Primary {
                self.save_profile(owner)
            } else {
                Task::none()
            };
        }
        if form.local_saved_profile.is_some() {
            if nav == Nav::Primary {
                if self.saved_local_model_verified(form) {
                    self.complete_form(owner);
                }
                return Task::none();
            }
            return Task::none();
        }
        if !form.wizard {
            return Task::none();
        }
        if form.key_only && nav == Nav::Primary {
            return self.save_profile(owner);
        }
        if form.submitting() {
            if nav == Nav::Primary {
                self.profile_send(owner);
            }
            return Task::none();
        }
        let blocked = self.profile_blocked(form).is_some();
        let before = form.current_step();
        let Some(form) = self.layers.profiles_mut() else {
            return Task::none();
        };
        match form.flow.update(nav, blocked) {
            Effect::Cancel => self.cancel_form(owner),
            Effect::Submit => self.save_profile(owner),
            Effect::Focus(forward) => crate::wizard::focus_step(forward),
            Effect::Moved => self.profile_entered(before),
            Effect::None => Task::none(),
        }
    }

    fn profile_entered(&mut self, before: Step) -> Task<Message> {
        let Some(form) = self.layers.profiles_mut() else {
            return Task::none();
        };
        match form.current_step() {
            Step::Name if !form.name_typed => form.name = form.derived_name(),
            step @ (Step::Model | Step::Routing) if form.is_openrouter() && before != step => {
                let picker = if step == Step::Model {
                    Picker::Primary
                } else {
                    Picker::Fallback
                };
                form.search_mut(picker).schedule(Instant::now());
            }
            _ => {}
        }
        crate::wizard::focus_first()
    }
}
