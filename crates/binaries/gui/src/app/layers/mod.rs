//! Interactive surfaces, in paint and input order.
use crate::prelude::*;

use client_state::re_exports::{DeviceId, ProfileId, ProjectId, SessionId};
use client_state::view::Q;

use super::close::Prompt as ClosePrompt;
use crate::approvals::{Draft, Key};
use crate::connection::{AddForm, DeviceName, DeviceWizard, RemoveAsk};
use crate::palette::PaletteState;
use crate::profiles::ProfileForm;
use crate::projects::{Dialog, EditDraft, wizard::Wizard};
use crate::queue::Editing;
use crate::settings::Modal;

pub(super) use confirm::view as confirm_view;
pub(crate) use confirm::{ConfirmMsg, Confirmation, Destructive, named_session};

pub(super) use input::mounted_gate;
pub(crate) use input::{gate, item_gate};
pub(super) use select::view as choices_view;
pub(crate) use select::{ChoiceEntry, ChoiceMsg, ChoiceState, Choices};

mod confirm;
mod input;
mod select;

pub(crate) fn owned_action(owner: LayerId, action: super::Message) -> super::Message {
    super::Message::FormAction {
        owner,
        action: Box::new(action),
    }
}

#[derive(Debug)]
pub(crate) enum Layer {
    Palette(Box<PaletteState>),
    Settings(Box<Modal>),
    Profiles(Box<ProfileForm>),
    Projects(Box<Dialog>),
    Wizard(Box<Wizard>),
    Device(Box<DeviceWizard>),
    Masters,
    Setup,
    ConnectForm(Box<AddForm>),
    DeviceRename(Box<DeviceName>),
    ProjectRename(Box<NameEdit<ProjectId>>),
    RevokeDevice(Box<Q<DeviceId>>),
    RemoveMaster(Box<RemoveAsk>),
    Sidebar,
    SessionMenu(Box<Q<SessionId>>),
    SessionRename(Box<(Q<SessionId>, String)>),
    DeleteSession(Box<Q<SessionId>>),
    Resend(Box<EditDraft>),
    ApprovalEditor(Box<(Key, Draft)>),
    QueueEdit(Box<Editing>),
    Choices(Box<Choices>),
    Confirmation(Box<Confirmation>),
    CloseConsent(Box<ClosePrompt>),
}

impl Layer {
    pub(crate) const fn is_inline(&self) -> bool {
        matches!(
            self,
            Self::SessionMenu(_)
                | Self::SessionRename(_)
                | Self::DeleteSession(_)
                | Self::Resend(_)
                | Self::QueueEdit(_)
                | Self::ApprovalEditor(_)
        )
    }
}

#[derive(Debug)]
pub(crate) struct NameEdit<I> {
    pub(crate) target: Q<I>,
    pub(crate) original: String,
    pub(crate) name: String,
}

impl<I> NameEdit<I> {
    pub(crate) fn new(target: Q<I>, name: String) -> Self {
        Self {
            target,
            original: name.clone(),
            name,
        }
    }

    pub(crate) fn dirty(&self) -> bool {
        self.original != self.name
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FlowResult {
    ProfileCreated(Q<ProfileId>),
    ProjectCreated(Q<ProjectId>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct LayerId(u64);

#[derive(Debug)]
struct Mounted {
    id: LayerId,
    parent: Option<LayerId>,
    layer: Layer,
}

#[derive(Debug, Default)]
pub(crate) struct LayerStack {
    stack: Vec<Mounted>,
    next: u64,
}

impl LayerStack {
    pub(crate) fn iter(&self) -> impl DoubleEndedIterator<Item = &Layer> {
        self.stack.iter().map(|mounted| &mounted.layer)
    }

    pub(crate) fn is_top_choice(&self, id: LayerId) -> bool {
        self.stack
            .last()
            .is_some_and(|mounted| mounted.id == id && matches!(mounted.layer, Layer::Choices(_)))
    }

    pub(crate) fn id_of(&self, layer: &Layer) -> Option<LayerId> {
        self.stack
            .iter()
            .find(|mounted| std::ptr::eq(layer, &mounted.layer))
            .map(|mounted| mounted.id)
    }

    pub(crate) fn top(&self) -> Option<&Layer> {
        self.stack.last().map(|mounted| &mounted.layer)
    }

    pub(crate) fn focus_key(&self) -> Option<LayerId> {
        self.stack.last().map(|mounted| mounted.id)
    }

    pub(crate) fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.stack
            .iter()
            .find(|mounted| mounted.id == id)
            .map(|mounted| &mounted.layer)
    }

    pub(crate) fn parent_of(&self, id: LayerId) -> Option<LayerId> {
        self.stack.iter().find(|mounted| mounted.id == id)?.parent
    }

    pub(crate) fn layer_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        self.stack
            .iter_mut()
            .find(|mounted| mounted.id == id)
            .map(|mounted| &mut mounted.layer)
    }

    /// Mounts a new owner above the exact active parent.
    pub(crate) fn push_child(&mut self, parent: LayerId, layer: Layer) -> Option<LayerId> {
        if self.focus_key() != Some(parent) {
            return None;
        }
        let child = self.mount(layer, Some(parent));
        let id = child.id;
        self.stack.push(child);
        Some(id)
    }

    pub(crate) fn close(&mut self, id: LayerId) -> Option<Layer> {
        let index = self.stack.iter().position(|mounted| mounted.id == id)?;
        Some(self.remove(index))
    }

    /// Closes the exact owner and reports its recorded parent, if still mounted.
    pub(crate) fn complete(&mut self, id: LayerId) -> Option<Option<LayerId>> {
        let parent = self.parent_of(id);
        self.close(id)?;
        Some(parent.filter(|parent| self.layer(*parent).is_some()))
    }

    fn mount(&mut self, layer: Layer, parent: Option<LayerId>) -> Mounted {
        self.next = self.next.saturating_add(1);
        Mounted {
            id: LayerId(self.next),
            layer,
            parent,
        }
    }

    fn push(&mut self, layer: Layer, parent: Option<LayerId>) {
        let mounted = self.mount(layer, parent);
        self.stack.push(mounted);
    }

    fn index(&self, matches: impl Fn(&Layer) -> bool) -> Option<usize> {
        self.stack
            .iter()
            .rposition(|mounted| matches(&mounted.layer))
    }

    fn remove(&mut self, index: usize) -> Layer {
        let removed = self.stack.remove(index);
        let mut removed_ids = vec![removed.id];
        self.stack.retain(|mounted| {
            let removed_parent = mounted
                .parent
                .is_some_and(|parent| removed_ids.contains(&parent));
            if removed_parent {
                removed_ids.push(mounted.id);
            }
            !removed_parent
        });
        removed.layer
    }

    pub(crate) fn active_frame(&self, layer: Option<&Layer>) -> bool {
        let Some(top) = self.stack.last() else {
            return layer.is_none();
        };
        match layer {
            Some(layer) => {
                std::ptr::eq(layer, &top.layer)
                    || (top.layer.is_inline()
                        && top.parent.is_some_and(|id| {
                            self.stack
                                .iter()
                                .any(|parent| parent.id == id && std::ptr::eq(layer, &parent.layer))
                        }))
            }
            None => top.layer.is_inline() && top.parent.is_none(),
        }
    }

    pub(crate) fn inline_widget<'a>(
        &self,
        content: iced::Element<'a, crate::app::Message>,
    ) -> iced::Element<'a, crate::app::Message> {
        let owner = self
            .stack
            .iter()
            .rev()
            .find(|frame| frame.layer.is_inline());
        mounted_gate(
            content,
            owner.is_some_and(|frame| self.focus_key() == Some(frame.id)),
            owner.map(|frame| frame.id),
        )
    }

    pub(crate) fn inline(&self) -> Option<&Layer> {
        self.top().filter(|layer| layer.is_inline())
    }

    pub(crate) fn sidebar_input(&self) -> bool {
        self.inline().is_none_or(|layer| {
            matches!(
                layer,
                Layer::SessionMenu(_) | Layer::SessionRename(_) | Layer::DeleteSession(_)
            )
        })
    }

    pub(crate) fn pane_input(&self, pane: crate::dock::Pane) -> bool {
        use crate::dock::Pane;
        match self.inline() {
            None => true,
            Some(Layer::QueueEdit(_)) => pane == Pane::Queue,
            Some(Layer::Resend(_) | Layer::ApprovalEditor(_)) => pane == Pane::Conversation,
            Some(_) => false,
        }
    }

    pub(crate) fn add_draft_id(&self) -> Option<LayerId> {
        self.index(|layer| matches!(layer, Layer::ConnectForm(_)))
            .and_then(|index| self.stack.get(index))
            .map(|mounted| mounted.id)
    }

    pub(crate) fn device_id(&self) -> Option<LayerId> {
        self.index(|layer| matches!(layer, Layer::Device(_)))
            .and_then(|index| self.stack.get(index))
            .map(|mounted| mounted.id)
    }

    pub(crate) fn approval_draft(&self, key: Key) -> Option<&Draft> {
        self.approval_editor()
            .filter(|(candidate, _)| *candidate == key)
            .map(|(_, draft)| draft)
    }

    pub(crate) fn approval_draft_mut(&mut self, key: Key) -> Option<&mut Draft> {
        self.approval_editor_mut()
            .filter(|(candidate, _)| *candidate == key)
            .map(|(_, draft)| draft)
    }

    pub(crate) fn profile_owner(&self) -> Option<LayerId> {
        let index = self.index(|layer| matches!(layer, Layer::Profiles(_)))?;
        self.stack.get(index).map(|mounted| mounted.id)
    }

    #[cfg(test)]
    pub(crate) fn profile_parent(&self) -> Option<LayerId> {
        let index = self.index(|layer| matches!(layer, Layer::Profiles(_)))?;
        self.stack.get(index)?.parent
    }

    pub(crate) fn wizard_id(&self) -> Option<LayerId> {
        self.stack
            .iter()
            .rev()
            .find(|mounted| matches!(mounted.layer, Layer::Wizard(_)))
            .map(|mounted| mounted.id)
    }

    pub(crate) fn wizard_at(&mut self, id: LayerId) -> Option<&mut Wizard> {
        self.stack.iter_mut().find_map(|mounted| {
            if mounted.id == id
                && let Layer::Wizard(wizard) = &mut mounted.layer
            {
                Some(wizard.as_mut())
            } else {
                None
            }
        })
    }

    #[cfg(test)]
    pub(crate) fn add_draft(&self) -> Option<&AddForm> {
        self.iter().rev().find_map(|layer| match layer {
            Layer::ConnectForm(form) => Some(form.as_ref()),
            _ => None,
        })
    }

    pub(crate) fn add_draft_mut(&mut self) -> Option<&mut AddForm> {
        self.stack
            .iter_mut()
            .rev()
            .find_map(|mounted| match &mut mounted.layer {
                Layer::ConnectForm(form) => Some(form.as_mut()),
                _ => None,
            })
    }

    pub(crate) fn sidebar(&self) -> bool {
        self.index(|layer| matches!(layer, Layer::Sidebar))
            .is_some()
    }

    pub(crate) fn set_sidebar(&mut self, open: bool) {
        self.set_unit(Layer::Sidebar, open);
    }

    pub(crate) fn setup_id(&self) -> Option<LayerId> {
        let index = self.index(|layer| matches!(layer, Layer::Setup))?;
        self.stack.get(index).map(|mounted| mounted.id)
    }

    pub(crate) fn set_setup(&mut self, open: bool) {
        self.set_unit(Layer::Setup, open);
    }

    #[cfg(test)]
    pub(crate) fn masters(&self) -> bool {
        self.index(|layer| matches!(layer, Layer::Masters))
            .is_some()
    }

    pub(crate) fn set_masters(&mut self, open: bool) {
        self.set_unit(Layer::Masters, open);
    }

    fn set_unit(&mut self, layer: Layer, open: bool) {
        let kind = std::mem::discriminant(&layer);
        let index = self.index(|existing| std::mem::discriminant(existing) == kind);
        match (index, open) {
            (Some(index), false) => {
                self.remove(index);
            }
            (None, true) => self.push(layer, None),
            (Some(_), true) | (None, false) => {}
        }
    }
}

impl super::App {
    /// A reply closes only its originating form. Any result goes to the
    /// recorded parent. The update boundary restores focus when needed.
    pub(crate) fn complete_form(&mut self, owner: LayerId, result: Option<FlowResult>) -> bool {
        let Some(parent) = self.layers.complete(owner) else {
            return false;
        };
        if let (Some(parent), Some(result)) = (parent, result) {
            self.apply_form_result(parent, result);
        }
        true
    }

    fn apply_form_result(&mut self, parent: LayerId, result: FlowResult) {
        match result {
            FlowResult::ProfileCreated(profile) => {
                let choice = self
                    .catalog
                    .offers
                    .get(&profile.master())
                    .and_then(|offers| offers.profiles.iter().find(|row| row.id == profile))
                    .map(crate::projects::wizard::choice_of);
                if let (Some(choice), Some(wizard)) = (choice, self.layers.wizard_at(parent))
                    && wizard.master() == Some(profile.master())
                {
                    wizard.accept_profile(choice);
                }
            }
            FlowResult::ProjectCreated(project) => {
                if let Some(wizard) = self.layers.wizard_at(parent) {
                    wizard.accept_project(project);
                }
            }
        }
    }
}

macro_rules! surface {
    ($variant:ident, $payload:ty, [$($get:ident)?], [$($get_mut:ident)?], $set:ident, $take:ident $(, $child:ident)?) => {
        impl LayerStack {
            $(
            pub(crate) fn $get(&self) -> Option<&$payload> {
                self.iter().rev().find_map(|layer| {
                    if let Layer::$variant(value) = layer { Some(value.as_ref()) } else { None }
                })
            }

            )?
            $(
                pub(crate) fn $get_mut(&mut self) -> Option<&mut $payload> {
                    self.stack.iter_mut().rev().find_map(|mounted| {
                        if let Layer::$variant(value) = &mut mounted.layer { Some(value.as_mut()) } else { None }
                    })
                }
            )?

            pub(crate) fn $set(&mut self, value: Option<$payload>) {
                let _ = self.$take();
                if let Some(value) = value {
                    let parent = surface!(@parent self $(, $child)?);
                    self.push(Layer::$variant(Box::new(value)), parent);
                }
            }

            pub(crate) fn $take(&mut self) -> Option<$payload> {
                let index = self.index(|layer| matches!(layer, Layer::$variant(_)))?;
                let Layer::$variant(value) = self.remove(index) else { return None };
                Some(*value)
            }
        }
    };
    (@parent $self:ident) => { None };
    (@parent $self:ident, child) => { $self.focus_key() };

}

surface!(
    Palette,
    PaletteState,
    [palette],
    [palette_mut],
    set_palette,
    take_palette
);
surface!(
    Settings,
    Modal,
    [settings_ui],
    [settings_ui_mut],
    set_settings_ui,
    take_settings_ui
);
surface!(
    Profiles,
    ProfileForm,
    [profiles],
    [profiles_mut],
    set_profiles,
    take_profiles
);
surface!(
    Projects,
    Dialog,
    [dialog],
    [dialog_mut],
    set_dialog,
    take_dialog
);
surface!(
    Wizard,
    Wizard,
    [wizard],
    [wizard_mut],
    set_wizard,
    take_wizard
);
surface!(
    Device,
    DeviceWizard,
    [device],
    [device_mut],
    set_device,
    take_device,
    child
);
surface!(
    SessionMenu,
    Q<SessionId>,
    [session_menu],
    [],
    set_session_menu,
    take_session_menu,
    child
);
surface!(
    SessionRename,
    (Q<SessionId>, String),
    [session_rename],
    [session_rename_mut],
    set_session_rename,
    take_session_rename,
    child
);
surface!(
    DeleteSession,
    Q<SessionId>,
    [],
    [],
    set_delete_session,
    take_delete_session,
    child
);
surface!(
    Resend,
    EditDraft,
    [resend],
    [resend_mut],
    set_resend,
    take_resend
);
surface!(
    QueueEdit,
    Editing,
    [queue_edit],
    [queue_edit_mut],
    set_queue_edit,
    take_queue_edit
);

surface!(
    Choices,
    Choices,
    [choices],
    [choices_mut],
    set_choices,
    take_choices,
    child
);

surface!(
    Confirmation,
    Confirmation,
    [confirmation],
    [],
    set_confirmation,
    take_confirmation,
    child
);

surface!(
    CloseConsent,
    ClosePrompt,
    [close_consent],
    [],
    set_close_consent,
    take_close_consent
);

surface!(
    ConnectForm,
    AddForm,
    [connect_form],
    [],
    set_connect_form,
    take_connect_form,
    child
);

surface!(
    DeviceRename,
    DeviceName,
    [device_rename],
    [device_rename_mut],
    set_device_rename,
    take_device_rename,
    child
);
surface!(
    ProjectRename,
    NameEdit<ProjectId>,
    [],
    [project_rename_mut],
    set_project_rename,
    take_project_rename,
    child
);
surface!(
    RevokeDevice,
    Q<DeviceId>,
    [],
    [],
    set_revoke_device,
    take_revoke_device,
    child
);
surface!(
    RemoveMaster,
    RemoveAsk,
    [],
    [remove_master_mut],
    set_remove_master,
    take_remove_master,
    child
);

surface!(
    ApprovalEditor,
    (Key, Draft),
    [approval_editor],
    [approval_editor_mut],
    set_approval_editor,
    take_approval_editor
);
