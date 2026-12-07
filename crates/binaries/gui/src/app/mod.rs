//! The iced application: state and subscriptions.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use client_state::re_exports::{ProjectId, SessionId};
use client_state::view::Q;
use iced::widget::text_editor;
use iced::{Subscription, keyboard, window};

use crate::approvals::Approvals;
use crate::connection::Connections;
use crate::conversation::keys::RowKey;
use crate::dock::{Node, Pane, Panes, SplitId};
use crate::layouts::Layout;
use crate::live::{self, IntentSink};
use crate::model::Model;
use crate::notify::{self, Notifier};
use crate::onboarding::Onboarding;
use crate::palette::{Cmd, PaletteMsg, PaletteState};
use crate::persist::{self, UiState};
use crate::profiles::ProfileForm;
use crate::projects::Catalog;
use crate::queue::QueueUi;
use crate::session_ui::SessionUi;
use crate::settings::{Modal, Settings, SettingsMsg};
use crate::theme::Pal;

pub(crate) use intents::Link;
#[cfg(test)]
pub(crate) use intents::MAX_OPEN;
pub(crate) use launch::run;
pub(crate) use message::Message;

mod appearance;
mod composer;
mod intents;
mod keys;
mod launch;
mod message;
mod panes;
mod prefs;
mod update;
mod view;

/// Main window title.
pub(crate) const TITLE: &str = "hn-code";
/// How often a waiting connect-a-device wizard asks the master.
const CLOCK_TICK: std::time::Duration = std::time::Duration::from_secs(30);
const DEVICE_POLL: std::time::Duration = std::time::Duration::from_secs(3);
/// Most recently run palette commands remembered.
const MAX_RECENT_CMDS: usize = 8;

/// The whole GUI state.
pub(crate) struct App {
    /// The latest merged snapshot, swapped whole.
    pub(crate) model: Arc<Model>,
    pub(crate) clock: crate::connection::Clock,
    /// Whether a runtime backs the window.
    pub(crate) link: Link,
    /// Where intents go; `None` without a running runtime.
    pub(crate) sink: Option<Arc<dyn IntentSink>>,
    /// Followed sessions, least recently shown first.
    pub(crate) opened: VecDeque<Q<SessionId>>,
    /// Approval answers in flight, open card editors and own outcomes.
    pub(crate) approvals: Approvals,
    /// Notification toasts and window focus.
    pub(crate) notify: Notifier,
    /// The masters pane.
    pub(crate) connection: Connections,
    pub(crate) active: Option<Q<SessionId>>,
    pub(crate) session_ui: HashMap<Q<SessionId>, SessionUi>,
    pub(crate) input: text_editor::Content,
    pub(crate) follow: bool,
    pub(crate) scroll: f32,
    pub(crate) restore: bool,
    pub(crate) collapsed: HashSet<Q<ProjectId>>,
    pub(crate) search: String,
    /// Expanded transcript rows, by stable key.
    pub(crate) toggled: HashSet<RowKey>,
    pub(crate) sidebar: bool,
    pub(crate) layout: Node,
    pub(crate) shown: Panes<bool>,
    pub(crate) saved_layouts: Vec<Layout>,
    pub(crate) maximized: Option<Pane>,
    pub(crate) layout_version: u64,
    pub(crate) active_pane: Pane,
    pub(crate) next_split: SplitId,
    pub(crate) palette: Option<PaletteState>,
    pub(crate) recent_cmds: Vec<Cmd>,
    pub(crate) settings: Settings,
    pub(crate) settings_ui: Option<Modal>,
    pub(crate) system_dark: bool,
    pub(crate) dark: bool,
    pal_from: Pal,
    theme_start: Option<Instant>,
    theme_t: f32,
    pub(crate) switch_start: Option<Instant>,
    pub(crate) switch_t: f32,
    /// Where UI state is saved; `None` disables saving.
    state_path: Option<PathBuf>,
    /// Shown above the dock until dismissed.
    pub(crate) notice: Option<String>,
    /// Queue pane state.
    pub(crate) queue: QueueUi,
    /// Session management, search, offers and branch-action state.
    pub(crate) catalog: Catalog,
    /// The model profile screen, when open.
    pub(crate) profiles: Option<ProfileForm>,
    /// First-run setup and its checklist.
    pub(crate) onboarding: Onboarding,
}

impl std::fmt::Debug for App {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("App")
            .field("active", &self.active)
            .field("link", &self.link)
            .field("active_pane", &self.active_pane)
            .field("shown", &self.shown)
            .finish_non_exhaustive()
    }
}

impl App {
    /// A shell over `model` restored from `state`, without a runtime.
    pub(crate) fn new(
        mut model: Model,
        state: UiState,
        system_dark: bool,
        state_path: Option<PathBuf>,
    ) -> Self {
        let settings = state.settings;
        let dark = settings.theme.resolve(system_dark);
        let next_split = state.layout.max_id().next();
        let active = model.newest();
        let clock = crate::connection::Clock::default();
        model.label_sessions(clock.offset);
        Self {
            model: Arc::new(model),
            clock,
            link: Link::Demo,
            sink: None,
            opened: VecDeque::new(),
            approvals: Approvals::default(),
            notify: Notifier::default(),
            connection: Connections::default(),
            active,
            session_ui: HashMap::new(),
            input: text_editor::Content::new(),
            follow: true,
            scroll: 0.0,
            restore: false,
            collapsed: HashSet::new(),
            search: String::new(),
            toggled: HashSet::new(),
            sidebar: state.sidebar,
            layout: state.layout,
            shown: state.shown,
            saved_layouts: state.layouts,
            maximized: None,
            layout_version: 0,
            active_pane: Pane::Conversation,
            next_split,
            palette: None,
            recent_cmds: Vec::new(),
            settings,
            settings_ui: None,
            system_dark,
            dark,
            pal_from: Pal::themed(dark, settings.accent),
            theme_start: None,
            theme_t: 1.0,
            switch_start: None,
            switch_t: 1.0,
            state_path,
            notice: None,
            queue: QueueUi::default(),
            catalog: Catalog::default(),
            profiles: None,
            onboarding: Onboarding::default(),
        }
    }

    /// The state that is saved between runs.
    pub(crate) fn ui_state(&self) -> UiState {
        UiState {
            layout: self.layout.clone(),
            shown: self.shown,
            sidebar: self.sidebar,
            settings: self.settings,
            layouts: self.saved_layouts.clone(),
        }
    }

    /// Saves UI state; a failure is logged and shown, never fatal.
    pub(crate) fn save(&mut self) {
        let Some(path) = &self.state_path else { return };
        if let Err(error) = persist::save(path, &self.ui_state()) {
            tracing::warn!(%error, "ui state not saved");
            self.notice = Some(error.to_string());
        }
    }

    /// Records a palette command as most recent.
    pub(crate) fn remember(&mut self, cmd: Cmd) {
        self.recent_cmds.retain(|c| *c != cmd);
        self.recent_cmds.insert(0, cmd);
        self.recent_cmds.truncate(MAX_RECENT_CMDS);
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            keyboard::listen().map(Message::Key),
            window::close_requests().map(Message::CloseRequested),
            notify::focus_events(),
            iced::time::every(CLOCK_TICK).map(|_| Message::ClockTick),
        ];
        let modal = self.settings_ui.as_ref();
        if modal.is_some_and(Modal::animating) {
            subs.push(window::frames().map(|_| Message::Settings(SettingsMsg::Frame)));
        }
        if self.theme_start.is_some() || self.switch_start.is_some() {
            subs.push(window::frames().map(Message::Frame));
        }
        if let Some(p) = &self.palette
            && p.animating()
        {
            subs.push(window::frames().map(|i| Message::Palette(PaletteMsg::Frame(i))));
        }
        if self
            .profiles
            .as_ref()
            .is_some_and(|f| f.search.due.is_some())
        {
            subs.push(
                iced::time::every(crate::profiles::TICK)
                    .map(|now| Message::Profiles(crate::profiles::ProfilesMsg::Tick(now))),
            );
        }
        if self.wizard_keys_active() {
            subs.push(iced::event::listen_raw(wizard_key));
        }
        if self
            .connection
            .device
            .as_ref()
            .is_some_and(crate::connection::DeviceWizard::waiting)
        {
            subs.push(
                iced::time::every(DEVICE_POLL).map(|_| crate::connection::DeviceMsg::Poll.into()),
            );
        }
        if let Link::Live(live) = &self.link {
            subs.push(Subscription::run_with(live.clone(), live::feed));
        }
        Subscription::batch(subs)
    }
}

/// Maps a raw key event to wizard navigation; seen even when a field used it.
fn wizard_key(
    event: iced::Event,
    _status: iced::event::Status,
    _window: window::Id,
) -> Option<Message> {
    crate::wizard::nav_key(&event).map(Message::WizardKey)
}
