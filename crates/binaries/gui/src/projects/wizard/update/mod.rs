//! Settings form events: opening, editing the draft and closing.
use crate::prelude::*;

use client_state::re_exports::SessionId;
use client_state::view::Q;
use iced::Task;

use crate::app::{App, Layer, Message};
use crate::wizard::{Nav, focus_first};

use super::{Wizard, WizardMsg};

/// Most rules one change may add.
const MAX_RULES: usize = 16;

impl App {
    /// Applies a form event.
    pub(crate) fn wizard_msg(&mut self, message: WizardMsg) -> Task<Message> {
        match message {
            WizardMsg::Open(session) => return self.wizard_open(session),
            WizardMsg::Close => return self.wizard_nav(Nav::Cancel),
            WizardMsg::Nav(nav) => return self.wizard_nav(nav),
            WizardMsg::AddModel => return self.wizard_add_model(),
            WizardMsg::Reload(master) => {
                let _ = self.refresh_offers(master);
            }
            WizardMsg::ReloadRules => self.wizard_read_rules(),
            edit => self.wizard_edit(edit),
        }
        Task::none()
    }

    /// Opens the settings of `session`.
    pub(crate) fn wizard_open(&mut self, session: Q<SessionId>) -> Task<Message> {
        if self.layers.wizard().is_some() {
            return Task::none();
        }
        let mut wizard = Wizard::new(session, self.active_environment(session));
        wizard.acknowledge();
        if let Some(parent) = self.layers.focus_key() {
            self.layers
                .push_child(parent, Layer::Wizard(Box::new(wizard)));
        } else {
            self.layers.set_wizard(Some(wizard));
        }
        self.wizard_read_rules();
        focus_first()
    }

    fn wizard_add_model(&mut self) -> Task<Message> {
        let Some(master) = self
            .layers
            .wizard()
            .filter(|w| !w.edits_locked())
            .and_then(Wizard::master)
        else {
            return Task::none();
        };
        self.profile_wizard_open(Some(master))
    }

    /// Edits of the draft; ignored while a request is in flight.
    fn wizard_edit(&mut self, message: WizardMsg) {
        let Some(w) = self.layers.wizard_mut() else {
            return;
        };
        if w.edits_locked() || w.existing.is_none() {
            return;
        }
        match message {
            WizardMsg::Profile(choice) => w.inputs_mut().profile = Some(choice),
            WizardMsg::Mode(mode) => w.inputs_mut().mode = mode,
            WizardMsg::Preset(preset) => w.inputs_mut().preset = preset,
            WizardMsg::Wait(wait) => w.inputs_mut().wait = wait,
            WizardMsg::WaitSeconds(text) => w.inputs_mut().wait_text = text,
            WizardMsg::RuleTool(text) => w.inputs_mut().rule.tool = text,
            WizardMsg::RuleEffect(effect) => w.inputs_mut().rule.effect = effect,
            WizardMsg::RuleKind(kind) => w.inputs_mut().rule.kind = kind,
            WizardMsg::RuleText(text) => w.inputs_mut().rule.text = text,
            WizardMsg::RuleAdd => match w.inputs().rule.build() {
                _ if w.inputs().rules.len() >= MAX_RULES => {
                    w.rule_error = Some(super::draft::RuleIssue::Limit(MAX_RULES));
                }
                Ok(rule) => {
                    w.inputs_mut().rules.push(rule);
                    w.rule_error = None;
                    w.inputs_mut().rule.text.clear();
                }
                Err(why) => w.rule_error = Some(why),
            },
            WizardMsg::RuleRemove(index) if index < w.inputs().rules.len() => {
                w.inputs_mut().rules.remove(index);
            }
            WizardMsg::RuleToggle(id) => match w.inputs().remove.iter().position(|r| *r == id) {
                Some(at) => {
                    w.inputs_mut().remove.remove(at);
                }
                None => w.inputs_mut().remove.push(id),
            },
            _ => {}
        }
    }

    fn wizard_nav(&mut self, nav: Nav) -> Task<Message> {
        let Some(w) = self.layers.wizard() else {
            return Task::none();
        };
        match nav {
            Nav::Next | Nav::Previous => crate::wizard::focus_step(nav == Nav::Next),
            Nav::Cancel | Nav::Esc => {
                if w.dirty() {
                    self.ask_discard();
                } else {
                    self.wizard_discard();
                }
                Task::none()
            }
            Nav::Discard => {
                self.wizard_discard();
                Task::none()
            }
            Nav::Primary => {
                if w.busy() || w.edits_locked() {
                    return Task::none();
                }
                if self.wizard_blocked(w).is_none() {
                    self.wizard_submit();
                    return Task::none();
                }
                match crate::form::Validate::validate(w).first() {
                    Some(issue) => iced::widget::operation::focus(issue.field.input_id()),
                    None => Task::none(),
                }
            }
            _ => Task::none(),
        }
    }

    pub(super) fn wizard_discard(&mut self) {
        if let Some(owner) = self.layers.wizard_id() {
            self.complete_form(owner);
        }
    }
}
