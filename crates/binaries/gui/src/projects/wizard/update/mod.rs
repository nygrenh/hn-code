//! Wizard events: opening, editing the draft, navigation and the folder check.
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::MasterPhase;
use iced::Task;

use crate::app::{App, Layer, Message};
use crate::form::Validate;
use crate::projects::CatalogMsg;
use crate::wizard::{Effect, Nav, focus_first, focus_step};

use super::{Kind, Wizard, WizardMsg, folder};

/// Most rules one change may add.
const MAX_RULES: usize = 16;

impl App {
    /// Applies a wizard event whose follow-up task is not needed.
    pub(crate) fn wizard_update(&mut self, message: WizardMsg) {
        drop(self.wizard_msg(message));
    }

    /// Applies a wizard event.
    pub(crate) fn wizard_msg(&mut self, message: WizardMsg) -> Task<Message> {
        match message {
            WizardMsg::Open(kind) => return self.wizard_open(kind, None),
            WizardMsg::Close => return self.wizard_nav(Nav::Cancel),
            WizardMsg::Nav(nav) => return self.wizard_nav(nav),
            WizardMsg::Leave(choice) => self.wizard_leave(choice),
            WizardMsg::AddModel => return self.wizard_add_model(),
            WizardMsg::AddProject => {
                if let Some(w) = self.layers.wizard().filter(|w| w.can_add_project()) {
                    return self.add_project_open(w.master());
                }
            }
            WizardMsg::Reload(master) => {
                let _ = self.refresh_offers(master);
            }
            WizardMsg::ReloadRules => self.wizard_read_rules(),
            WizardMsg::FolderChecked(layer, number, result) => {
                return self.wizard_checked(layer, number, result);
            }
            edit => self.wizard_edit(edit),
        }
        Task::none()
    }

    /// Opens a wizard; `master` overrides the first connected one.
    pub(crate) fn wizard_open(&mut self, kind: Kind, master: Option<MasterId>) -> Task<Message> {
        if kind == Kind::Project {
            return self.add_project_open(master);
        }
        if self.layers.wizard().is_some() {
            return Task::none();
        }
        let ready = |app: &Self| {
            app.model
                .masters
                .iter()
                .find(|m| matches!(m.phase, MasterPhase::Ready))
                .map(|m| m.id)
        };
        let master = match kind {
            Kind::Settings(session) => Some(session.master()),
            _ => master.or_else(|| ready(self)),
        };
        let mut wizard = Wizard::new(kind, master);
        if kind == Kind::Session {
            let mut open = self
                .model
                .list
                .projects
                .iter()
                .filter(|p| !p.archived && (master.is_none() || Some(p.id.master()) == master));
            if let (Some(only), None) = (open.next(), open.next()) {
                wizard.inputs_mut().project = Some(only.id);
                wizard.inputs_mut().master = Some(only.id.master());
                wizard.flow.show(1);
            }
        }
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

    pub(crate) fn add_project_open(&mut self, master: Option<MasterId>) -> Task<Message> {
        if self.layers.wizard().is_some_and(|w| !w.can_add_project()) {
            return Task::none();
        }
        let master = master.or_else(|| {
            self.model
                .masters
                .iter()
                .find(|row| row.phase == MasterPhase::Ready)
                .map(|row| row.id)
        });
        let form = Wizard::new(Kind::Project, master);
        if let Some(parent) = self.layers.focus_key() {
            self.layers
                .push_child(parent, Layer::Wizard(Box::new(form)));
        } else {
            self.layers.set_wizard(Some(form));
        }
        focus_first()
    }

    fn wizard_add_model(&mut self) -> Task<Message> {
        let Some(master) = self
            .layers
            .wizard()
            .filter(|w| !w.edits_locked() && w.created.is_none())
            .and_then(Wizard::master)
        else {
            return Task::none();
        };
        self.profile_wizard_open(Some(master))
    }

    /// Edits of the draft; ignored once the choices were committed.
    fn wizard_edit(&mut self, message: WizardMsg) {
        let Some(w) = self.layers.wizard_mut() else {
            return;
        };
        if w.edits_locked() || (matches!(w.kind, Kind::Settings(_)) && w.existing.is_none()) {
            return;
        }
        match message {
            WizardMsg::Master(master) if w.inputs().project.is_none() => {
                w.inputs_mut().master = Some(master);
                w.inputs_mut().profile = None;
                w.folder_ok = None;
                w.folder_error = None;
            }
            WizardMsg::Project(project) if w.kind == Kind::Session && w.created.is_none() => {
                w.select_project(project);
            }
            WizardMsg::Folder(text) if w.kind == Kind::Project => {
                w.inputs_mut().folder = text;
                w.folder_error = None;
            }
            WizardMsg::Name(text) if w.kind == Kind::Project => w.inputs_mut().name = Some(text),
            WizardMsg::Branch(text) => w.inputs_mut().branch = text,
            WizardMsg::Profile(choice) if w.created.is_none() => {
                w.inputs_mut().profile = Some(choice)
            }
            WizardMsg::Mode(mode) if w.created.is_none() => w.inputs_mut().mode = mode,
            WizardMsg::Preset(preset) => w.inputs_mut().preset = preset,
            WizardMsg::Wait(wait) => w.inputs_mut().wait = wait,
            WizardMsg::WaitSeconds(text) => w.inputs_mut().wait_text = text,
            WizardMsg::Title(text) if w.created.is_none() => w.inputs_mut().title = text,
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
        if self.layers.wizard().is_none() {
            return Task::none();
        }
        if self.layers.confirmation() == Some(&crate::app::Confirmation::LeaveWizard) {
            if matches!(nav, Nav::Esc | Nav::Back) {
                self.wizard_leave(super::Leave::Stay);
            }
            return Task::none();
        }
        if matches!(nav, Nav::Next | Nav::Previous) {
            return focus_step(matches!(nav, Nav::Next));
        }
        if self.wizard_closes(nav) {
            self.wizard_close(nav);
            return Task::none();
        }
        let Some(w) = self.layers.wizard() else {
            return Task::none();
        };
        if nav == Nav::Discard {
            self.wizard_discard();
            return Task::none();
        }
        if w.busy() || w.checking.is_some() {
            return Task::none();
        }
        if nav == Nav::Primary && w.edits_locked() && self.wizard_blocked(w).is_none() {
            self.wizard_run();
            return Task::none();
        }
        if w.edits_locked() {
            return Task::none();
        }
        if w.created.is_some() && matches!(nav, Nav::Edit(0..=2) | Nav::Edit(5)) {
            return Task::none();
        }
        let blocked = self.wizard_blocked(w);
        if nav == Nav::Primary && blocked.is_none() && self.wizard_needs_check() {
            return self.wizard_check();
        }
        self.wizard_effect(nav, blocked)
    }

    fn wizard_effect(&mut self, nav: Nav, blocked: Option<String>) -> Task<Message> {
        let Some(w) = self.layers.wizard_mut() else {
            return Task::none();
        };
        if w.kind != Kind::Session {
            if nav == Nav::Primary {
                if blocked.is_none() {
                    self.wizard_submit();
                } else {
                    w.flow.attempt();
                    if let Some(issue) = w.validate().first() {
                        return iced::widget::operation::focus(issue.field.input_id());
                    }
                    return focus_first();
                }
            }
            return Task::none();
        }
        match w.flow.update(nav, blocked.is_some()) {
            Effect::Cancel => self.wizard_close(nav),
            Effect::Submit => self.wizard_submit(),
            Effect::Focus(forward) => return focus_step(forward),
            Effect::Moved => return focus_first(),
            Effect::None if nav == Nav::Primary => return focus_first(),
            Effect::None => {}
        }
        Task::none()
    }

    fn wizard_needs_check(&self) -> bool {
        self.layers.wizard().is_some_and(|w| {
            w.kind == Kind::Project
                && self.wizard_master_local(w.master())
                && !folder::home_relative(&w.inputs().folder)
                && w.folder_ok.as_deref() != Some(w.inputs().folder.trim())
        })
    }

    fn wizard_check(&mut self) -> Task<Message> {
        let Some(layer) = self.layers.wizard_id() else {
            return Task::none();
        };
        let Some(w) = self.layers.wizard_mut() else {
            return Task::none();
        };
        let Some(next) = w.checks.checked_add(1) else {
            w.folder_error = Some(folder::CheckError::TaskStopped);
            return Task::none();
        };
        w.checks = next;
        let number = w.checks;
        w.checking = Some(number);
        let path = w.inputs().folder.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || folder::inspect(&path))
                    .await
                    .unwrap_or(Err(folder::CheckError::TaskStopped))
            },
            move |result| {
                Message::Catalog(CatalogMsg::Wizard(WizardMsg::FolderChecked(
                    layer, number, result,
                )))
            },
        )
    }

    /// A folder check answered; one the wizard no longer waits for is ignored.
    fn wizard_checked(
        &mut self,
        layer: crate::app::LayerId,
        number: u64,
        result: Result<(), folder::CheckError>,
    ) -> Task<Message> {
        if self.layers.wizard_id() != Some(layer) {
            return Task::none();
        }
        let Some(w) = self
            .layers
            .wizard_at(layer)
            .filter(|w| w.checking == Some(number))
        else {
            return Task::none();
        };
        w.checking = None;
        match result {
            Ok(()) => {
                w.folder_ok = Some(w.inputs().folder.trim().to_owned());
                self.wizard_effect(Nav::Primary, None)
            }
            Err(why) => {
                w.folder_error = Some(why);
                w.flow.attempt();
                Task::none()
            }
        }
    }
}

impl Wizard {
    fn can_add_project(&self) -> bool {
        self.kind == Kind::Session && !self.edits_locked() && self.created.is_none()
    }
}
