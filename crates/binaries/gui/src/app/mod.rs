//! The iced application: state and subscriptions.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use client_state::re_exports::{ProjectId, SessionId};
use client_state::view::{IntentId, Q};
use iced::widget::text_editor;
use iced::{Subscription, window};

use crate::app::undo::Undo;
use crate::connection::Connections;
use crate::conversation::keys::RowKey;
use crate::dock::{Node, Pane, Panes, SplitId};
use crate::layouts::Layout;
use crate::live::{self, IntentSink};
use crate::model::Model;
use crate::notify::{self, Notifier};
use crate::palette::{Cmd, PaletteMsg};
use crate::persist::{self, UiState, WorkspaceState};
use crate::projects::Catalog;
use crate::queue::QueueUi;
use crate::session_ui::SessionUi;
use crate::settings::{Modal, Settings, SettingsMsg};
use crate::theme::Pal;

pub(crate) use commands::{Availability, CommandId};
#[cfg(test)]
pub(crate) use intents::MAX_OPEN;
pub(crate) use intents::{Link, LinkDown};
pub(crate) use launch::run;
pub(crate) use layers::{ConfirmMsg, Confirmation, Layer, LayerId, LayerStack, NameEdit};
pub(crate) use message::Message;
pub(crate) use notices::{Cause, LocalOperation, Retry, Severity};
pub(crate) use undo::{PendingArchive, PendingArchiveState, UndoToken};

mod appearance;
mod close;
mod commands;
mod composer;
mod intents;
mod keys;
mod launch;
pub(crate) mod layers;
mod message;
mod notices;
mod panes;
mod prefs;
mod save;
mod undo;
mod update;
mod view;
mod viewport;
mod workspace;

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
    pub(crate) viewport: iced::Size,
    window: Option<window::Id>,
    /// Whether a runtime backs the window.
    pub(crate) link: Link,
    /// Where intents go; `None` without a running runtime.
    pub(crate) sink: Option<Arc<dyn IntentSink>>,
    /// Followed sessions, least recently shown first.
    pub(crate) opened: VecDeque<Q<SessionId>>,
    /// Notification toasts and window focus.
    pub(crate) notify: Notifier,
    /// The masters pane.
    pub(crate) connection: Connections,
    pub(crate) active: Option<Q<SessionId>>,
    pub(crate) session_ui: HashMap<Q<SessionId>, SessionUi>,
    pub(crate) input: text_editor::Content,
    /// Set by `--gallery`; replaces the window content.
    pub(crate) gallery: Option<crate::gallery::Gallery>,
    pub(crate) follow: bool,
    pub(crate) scroll: f32,
    pub(crate) restore: bool,
    /// The prompt logo and its director.
    pub(crate) logo: crate::logo::LogoHost,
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
    pub(crate) layers: layers::LayerStack,
    pub(crate) recent_cmds: Vec<Cmd>,
    pub(crate) settings: Settings,
    pub(crate) settings_version: u64,
    pub(crate) system_dark: bool,
    pub(crate) dark: bool,
    pal_from: Pal,
    theme_start: Option<Instant>,
    theme_t: f32,
    pub(crate) switch_start: Option<Instant>,
    pub(crate) switch_t: f32,
    /// Where UI state is saved; `None` disables saving.
    state_path: Option<PathBuf>,
    writer: save::StateWriter,
    close: close::CloseState,
    /// Shown above the dock until dismissed.
    pub(crate) notices: notices::Notices,
    pub(crate) undo: Option<Undo>,
    next_undo_token: u64,
    pub(crate) pending_archives: HashMap<client_state::view::IntentId, PendingArchiveState>,
    /// Queue pane state.
    pub(crate) queue: QueueUi,
    /// Session management, search, offers and branch-action state.
    pub(crate) catalog: Catalog,
    /// The model profile screen, when open.
    /// First-run setup and its checklist.
    pub(crate) setup: crate::setup::Setup,
    /// Persistent workspace preferences and locally recovered text.
    pub(crate) workspace: WorkspaceState,
    recovery_sources:
        HashMap<(Q<SessionId>, client_state::view::IntentId), persist::LocalRecoveryId>,
    /// An active session restored after its owning master list is authoritative.
    restored_active: Option<Q<SessionId>>,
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
        let saved_active = state.workspace.active_session;
        let restored_active = saved_active.filter(|session| model.row(*session).is_none());
        let active = if restored_active.is_some() {
            None
        } else {
            saved_active.or_else(|| model.newest())
        };
        let clock = crate::connection::Clock::default();
        model.label_sessions(clock.offset);
        let mut app = Self {
            model: Arc::new(model),
            clock,
            viewport: viewport::DEFAULT_SIZE,
            window: None,
            link: Link::Demo,
            sink: None,
            opened: VecDeque::new(),
            notify: Notifier::default(),
            connection: Connections::default(),
            active,
            session_ui: HashMap::new(),
            input: text_editor::Content::new(),
            gallery: None,
            follow: true,
            scroll: 0.0,
            restore: false,
            logo: crate::logo::LogoHost::new(),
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
            layers: layers::LayerStack::default(),
            recent_cmds: Vec::new(),
            settings,
            settings_version: 0,
            system_dark,
            dark,
            pal_from: Pal::themed(dark, settings.accent),
            theme_start: None,
            theme_t: 1.0,
            switch_start: None,
            switch_t: 1.0,
            state_path,
            writer: save::StateWriter::default(),
            close: close::CloseState::default(),
            notices: notices::Notices::default(),
            undo: None,
            next_undo_token: 0,
            pending_archives: HashMap::new(),
            queue: QueueUi::default(),
            catalog: Catalog::default(),
            setup: crate::setup::Setup::default(),
            workspace: state.workspace.clone(),
            recovery_sources: HashMap::new(),
            restored_active,
        };
        let workspace = app.workspace.clone();
        app.restore_workspace(&workspace);
        app
    }

    /// The state that is saved between runs.
    pub(crate) fn capture_ui_state(&self) -> UiState {
        let mut workspace = self.workspace.clone();
        workspace.active_session = self.active.or(self.restored_active);
        workspace.collapsed_projects = self.collapsed.iter().copied().collect();
        workspace.collapsed_projects.sort_unstable();
        workspace.active_pane = self.shown[self.active_pane].then_some(self.active_pane);
        workspace.composer_drafts = self
            .session_ui
            .iter()
            .filter(|(_, ui)| !ui.draft.is_empty())
            .map(|(session, ui)| persist::ComposerDraft {
                session: *session,
                text: ui.draft.clone(),
            })
            .collect();
        if let Some(session) = self.active {
            let text = self.input.text();
            if !text.is_empty() {
                workspace
                    .composer_drafts
                    .retain(|draft| draft.session != session);
                workspace
                    .composer_drafts
                    .push(persist::ComposerDraft { session, text });
            } else {
                workspace
                    .composer_drafts
                    .retain(|draft| draft.session != session);
            }
        }
        workspace.composer_overrides = self
            .catalog
            .overrides
            .iter()
            .filter(|(_, overrides)| **overrides != client_state::view::TurnOverrides::default())
            .map(|(session, overrides)| persist::ComposerOverride {
                session: *session,
                overrides: *overrides,
            })
            .collect();
        workspace
            .composer_overrides
            .sort_by_key(|kept| kept.session);
        UiState {
            layout: self.layout.clone(),
            shown: self.shown,
            sidebar: self.sidebar,
            settings: self.settings,
            layouts: self.saved_layouts.clone(),
            workspace,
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
            iced::event::listen_raw(key_event),
            window::open_events().map(Message::WindowOpened),
            window::resize_events().map(|(id, size)| Message::WindowResized(id, size)),
            window::close_requests().map(Message::CloseRequested),
            notify::focus_events(),
            iced::time::every(CLOCK_TICK).map(|_| Message::ClockTick),
        ];
        let modal = self.layers.settings_ui();
        if modal.is_some_and(Modal::animating) {
            subs.push(window::frames().map(|_| Message::Settings(SettingsMsg::Frame)));
        }
        if self.theme_start.is_some() || self.switch_start.is_some() || self.undo.is_some() {
            subs.push(window::frames().map(Message::Frame));
        }
        if let Some(p) = self.layers.palette()
            && p.animating()
        {
            subs.push(window::frames().map(|i| Message::Palette(PaletteMsg::Frame(i))));
        }
        if self
            .layers
            .profiles()
            .is_some_and(|f| f.search.due.is_some())
        {
            subs.push(
                iced::time::every(crate::profiles::TICK)
                    .map(|now| Message::Profiles(crate::profiles::ProfilesMsg::Tick(now))),
            );
        }
        if self
            .layers
            .device()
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

fn key_event(
    event: iced::Event,
    status: iced::event::Status,
    _window: window::Id,
) -> Option<Message> {
    if let iced::Event::Keyboard(event) = event {
        return Some(Message::Key(event, status));
    }
    None
}
