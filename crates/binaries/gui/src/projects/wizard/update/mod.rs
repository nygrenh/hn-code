//! Wizard events: opening, editing the draft, navigation and the folder check.
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::MasterPhase;
use iced::Task;

use crate::app::{App, Message};
use crate::projects::CatalogMsg;
use crate::wizard::{Effect, Nav, focus_first, focus_step};

use super::check::choice_of;
use super::{Kind, Page, Wizard, WizardMsg, folder};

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
        if let Kind::Settings(session) = kind {
            let Some(view) = self.model.transcript(session) else {
                self.notice(
                    crate::app::Severity::Info,
                    crate::app::Cause::SessionNotOpen,
                    Some(session.master()),
                );
                return Task::none();
            };
            wizard.mode = view.mode;
            wizard.original_mode = view.mode;
            wizard.profile = self
                .catalog
                .offers
                .get(&session.master())
                .and_then(|o| {
                    o.profiles
                        .iter()
                        .find(|p| Some(*p.id.id()) == view.default_profile)
                })
                .map(choice_of);
            wizard.original_profile = wizard.profile.clone();
        }
        if kind == Kind::Session {
            let mut open = self
                .model
                .list
                .projects
                .iter()
                .filter(|p| !p.archived && (master.is_none() || Some(p.id.master()) == master));
            if let (Some(only), None) = (open.next(), open.next()) {
                wizard.project = Some(only.id);
                wizard.master = Some(only.id.master());
                wizard.flow.show(1);
            }
        }
        self.layers.set_wizard(Some(wizard));
        self.wizard_read_rules();
        focus_first()
    }

    fn wizard_add_model(&mut self) -> Task<Message> {
        let Some(master) = self.layers.wizard().and_then(|w| w.master) else {
            return Task::none();
        };
        self.layers
            .push_profile(crate::profiles::ProfileForm::adding(Some(master), false));
        self.profile_defaults();
        focus_first()
    }

    /// Edits of the draft; ignored once the choices were committed.
    fn wizard_edit(&mut self, message: WizardMsg) {
        let Some(w) = self.layers.wizard_mut() else {
            return;
        };
        if w.busy() || !w.flow.submission.phases().is_empty() {
            return;
        }
        w.flow.touch();
        match message {
            WizardMsg::Master(master) if w.project.is_none() => {
                w.master = Some(master);
                w.profile = None;
            }
            WizardMsg::Project(project) if w.kind == Kind::Session => {
                w.project = Some(project);
                w.adding = false;
                if w.master != Some(project.master()) {
                    w.profile = None;
                }
                w.master = Some(project.master());
            }
            WizardMsg::AddProject if w.kind == Kind::Session && w.registered.is_none() => {
                w.adding = true;
                w.project = None;
            }
            WizardMsg::Folder(text) if w.registered.is_none() => {
                w.folder = text;
                w.folder_error = None;
            }
            WizardMsg::Name(text) if w.registered.is_none() => w.name = Some(text),
            WizardMsg::Branch(text) => w.branch = text,
            WizardMsg::Profile(choice) => w.profile = Some(choice),
            WizardMsg::Mode(mode) => w.mode = mode,
            WizardMsg::Preset(preset) => w.preset = preset,
            WizardMsg::Wait(wait) => w.wait = wait,
            WizardMsg::WaitSeconds(text) => w.wait_text = text,
            WizardMsg::Title(text) => w.title = text,
            WizardMsg::RuleTool(text) => w.rule.tool = text,
            WizardMsg::RuleEffect(effect) => w.rule.effect = effect,
            WizardMsg::RuleKind(kind) => w.rule.kind = kind,
            WizardMsg::RuleText(text) => w.rule.text = text,
            WizardMsg::RuleAdd => match w.rule.build() {
                _ if w.rules.len() >= MAX_RULES => {
                    w.rule_error = Some(format!("At most {MAX_RULES} rules"));
                }
                Ok(rule) => {
                    w.rules.push(rule);
                    w.rule_error = None;
                    w.rule.text.clear();
                }
                Err(why) => w.rule_error = Some(why.into()),
            },
            WizardMsg::RuleRemove(index) if index < w.rules.len() => {
                w.rules.remove(index);
            }
            WizardMsg::RuleToggle(id) => match w.remove.iter().position(|r| *r == id) {
                Some(at) => {
                    w.remove.remove(at);
                }
                None => w.remove.push(id),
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
        if matches!(nav, Nav::Back | Nav::Esc) {
            self.wizard_drop_conflict();
        }
        let Some(w) = self.layers.wizard() else {
            return Task::none();
        };
        if nav == Nav::Primary && self.wizard_done(w) {
            return self.wizard_finish();
        }
        let blocked = self.wizard_blocked(w);
        if nav == Nav::Primary && blocked.is_none() && self.wizard_needs_check() {
            return self.wizard_check();
        }
        self.wizard_effect(nav, blocked)
    }

    /// Runs the flow on `nav` and carries out what it asks.
    fn wizard_effect(&mut self, nav: Nav, blocked: Option<String>) -> Task<Message> {
        let Some(w) = self.layers.wizard_mut() else {
            return Task::none();
        };
        match w.flow.update(nav, blocked.as_deref()) {
            Effect::ConfirmDiscard => self.ask_discard(),
            Effect::Cancel => {
                self.wizard_drop_conflict();
                self.layers.set_wizard(None);
            }
            Effect::Submit => self.wizard_submit(),
            Effect::Retry(index) => self.wizard_run(index),
            Effect::Finish => return self.wizard_finish(),
            Effect::Focus(forward) => return focus_step(forward),
            Effect::Moved => return focus_first(),
            Effect::None => {}
        }
        Task::none()
    }

    /// Whether leaving this page must first look at the folder on this computer.
    fn wizard_needs_check(&self) -> bool {
        let Some(w) = self.layers.wizard() else {
            return false;
        };
        let on_folder = match w.page() {
            Page::Folder => true,
            Page::Project => self.wizard_adding(w) && w.registered.is_none(),
            _ => false,
        };
        on_folder
            && self.wizard_master_local(w.master)
            && w.folder_ok.as_deref() != Some(w.folder.trim())
    }

    fn wizard_check(&mut self) -> Task<Message> {
        let Some(layer) = self.layers.wizard_id() else {
            return Task::none();
        };
        let Some(w) = self.layers.wizard_mut() else {
            return Task::none();
        };
        w.checks += 1;
        let number = w.checks;
        w.checking = Some(number);
        let path = w.folder.clone();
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
                w.folder_ok = Some(w.folder.trim().to_owned());
                self.wizard_effect(Nav::Primary, None)
            }
            Err(why) => {
                w.folder_error = Some(folder::Issue::Local(why));
                w.flow.attempt();
                Task::none()
            }
        }
    }

    /// The done screen's action.
    fn wizard_finish(&mut self) -> Task<Message> {
        let Some(w) = self.layers.take_wizard() else {
            return Task::none();
        };
        match w.kind {
            Kind::Project => {
                let mut next = Wizard::new(Kind::Session, w.master);
                next.project = w.registered;
                next.profile = w.profile;
                next.flow.show(1);
                self.layers.set_wizard(Some(next));
                return focus_first();
            }
            Kind::Session => {
                if let Some(session) = w.created {
                    self.onboarding.dismissed = true;
                    self.onboarding.active = false;
                    self.switch_to(session);
                    self.open_active();
                }
            }
            Kind::Settings(_) => {}
        }
        Task::none()
    }
}
