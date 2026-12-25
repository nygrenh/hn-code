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
use crate::conversation::window::ScrollState;
use crate::live::{self, IntentSink};
use crate::model::Model;
use crate::palette::{Cmd, PaletteMsg};
use crate::perf::{self, Perf};
use crate::persist::{self, UiState, WorkspaceState};
use crate::projects::Catalog;
use crate::queue::QueueUi;
use crate::session_ui::SessionUi;
use crate::settings::{Modal, SettingsMsg};

pub(crate) use appearance::Appearance;
pub(crate) use commands::{Availability, CommandId};
pub(crate) use feedback::{Event, Feedback, FeedbackMsg, LocalOperation, Severity};
#[cfg(test)]
pub(crate) use intents::MAX_OPEN;
pub(crate) use intents::{Link, LinkDown};
pub(crate) use keys::relevant as relevant_key;
pub(crate) use launch::run;
pub(crate) use layers::{ConfirmMsg, Confirmation, Layer, LayerId, LayerStack, NameEdit};
pub(crate) use message::Message;
pub(crate) use undo::{PendingArchive, PendingArchiveState, UndoToken};
#[cfg(test)]
pub(crate) use view::SLOW_NOTE;
pub(crate) use workbench::Workbench;

mod appearance;
mod close;
mod commands;
mod composer;
pub(crate) mod feedback;
mod intents;
mod keys;
mod launch;
pub(crate) mod layers;
mod message;
mod panes;
mod prefs;
mod save;
mod timing;
mod undo;
mod update;
mod view;
mod viewport;
mod workbench;
mod workspace;

/// Main window title.
pub(crate) const TITLE: &str = "hn-code";
const CLOCK_TICK: std::time::Duration = std::time::Duration::from_secs(30);
/// How often a running script's card is brought up to date.
const SCRIPT_TICK: std::time::Duration = std::time::Duration::from_secs(1);
/// How often a waiting connect-a-device wizard asks the master.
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
    /// A session that could not be followed; its conversation shows why.
    pub(crate) open_failure: Option<(Q<SessionId>, Arc<Error>)>,
    /// A draft that could not be sent; the composer shows why until it changes.
    pub(crate) send_failure: Option<(Q<SessionId>, Arc<Error>)>,
    /// The card lane and window focus.
    pub(crate) feedback: Feedback,
    /// The masters pane.
    pub(crate) connection: Connections,
    pub(crate) active: Option<Q<SessionId>>,
    pub(crate) session_ui: HashMap<Q<SessionId>, SessionUi>,
    pub(crate) input: text_editor::Content,
    /// Set by `--gallery`; replaces the window content.
    pub(crate) gallery: Option<crate::gallery::Gallery>,
    /// Where the shown transcript is scrolled.
    pub(crate) scroll: ScrollState,
    /// The prompt logo and its director.
    pub(crate) logo: crate::logo::LogoHost,
    pub(crate) collapsed: HashSet<Q<ProjectId>>,
    pub(crate) search: String,
    /// Expanded transcript rows, by stable key.
    pub(crate) toggled: HashSet<RowKey>,
    /// Exact arguments and the place among the waiting approvals.
    pub(crate) approvals: crate::approvals::ApprovalsUi,
    /// Notes typed on plan cards.
    pub(crate) plans: crate::plans::PlansUi,
    pub(crate) summaries: crate::summaries::SummariesUi,
    /// The question of the open session, which model writes a summary.
    pub(crate) choice: client_present::ChoiceWatch,
    /// Whether the details of the used space are open.
    pub(crate) context_open: bool,
    /// The pages of open scripts.
    pub(crate) scripts: crate::conversation::script::ScriptsUi,
    pub(crate) sidebar: bool,
    pub(crate) workbench: Workbench,
    pub(crate) layers: layers::LayerStack,
    pub(crate) recent_cmds: Vec<Cmd>,
    pub(crate) appearance: Appearance,
    /// When the shown session last changed; its transcript fades in from then.
    pub(crate) switch_start: Option<Instant>,
    /// Where UI state is saved; `None` disables saving.
    state_path: Option<PathBuf>,
    writer: save::StateWriter,
    close: close::CloseState,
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
    /// How long the UI thread's work takes.
    pub(crate) perf: Perf,
}

impl std::fmt::Debug for App {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("App")
            .field("active", &self.active)
            .field("link", &self.link)
            .field("workbench", &self.workbench)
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
        let saved_active = state.workspace.active_session;
        let restored_active = saved_active.filter(|session| model.row(*session).is_none());
        let active = if restored_active.is_some() {
            None
        } else {
            saved_active.or_else(|| model.newest())
        };
        let clock = crate::connection::Clock::default();
        model.label_sessions(clock.offset);
        let workbench = Workbench::new(
            state.layout,
            state.shown,
            state.layouts,
            state.workspace.active_pane,
        );
        let mut app = Self {
            model: Arc::new(model),
            clock,
            viewport: viewport::DEFAULT_SIZE,
            window: None,
            link: Link::Demo,
            sink: None,
            opened: VecDeque::new(),
            open_failure: None,
            send_failure: None,
            feedback: Feedback::default(),
            connection: Connections::default(),
            active,
            session_ui: HashMap::new(),
            input: text_editor::Content::new(),
            gallery: None,
            scroll: ScrollState::default(),
            logo: crate::logo::LogoHost::new(),
            collapsed: HashSet::new(),
            search: String::new(),
            toggled: HashSet::new(),
            approvals: crate::approvals::ApprovalsUi::default(),
            plans: crate::plans::PlansUi::default(),
            summaries: crate::summaries::SummariesUi::default(),
            choice: client_present::ChoiceWatch::default(),
            context_open: false,
            scripts: crate::conversation::script::ScriptsUi::default(),
            sidebar: state.sidebar,
            workbench,
            layers: layers::LayerStack::default(),
            recent_cmds: Vec::new(),
            appearance: Appearance::new(state.settings, system_dark),
            switch_start: None,
            state_path,
            writer: save::StateWriter::default(),
            close: close::CloseState::default(),
            undo: None,
            next_undo_token: 0,
            pending_archives: HashMap::new(),
            queue: QueueUi::default(),
            catalog: Catalog::default(),
            setup: crate::setup::Setup::default(),
            workspace: state.workspace.clone(),
            recovery_sources: HashMap::new(),
            restored_active,
            perf: Perf::default(),
        };
        let workspace = app.workspace.clone();
        app.restore_workspace(&workspace);
        app.mark_saved();
        app
    }

    /// Records a palette command as most recent.
    pub(crate) fn remember(&mut self, cmd: Cmd) {
        self.recent_cmds.retain(|c| *c != cmd);
        self.recent_cmds.insert(0, cmd);
        self.recent_cmds.truncate(MAX_RECENT_CMDS);
    }

    pub(crate) fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            iced::event::listen_raw(key_event),
            window::open_events().map(Message::WindowOpened),
            window::resize_events().map(|(id, size)| Message::WindowResized(id, size)),
            window::close_requests().map(Message::CloseRequested),
            feedback::focus_events(),
            iced::time::every(CLOCK_TICK).map(|_| Message::ClockTick),
        ];
        let modal = self.layers.settings_ui();
        if modal.is_some_and(Modal::animating) {
            subs.push(window::frames().map(|_| Message::Settings(SettingsMsg::Frame)));
        }
        if self.appearance.fading() {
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
        if self.environment_watching() {
            subs.push(
                iced::time::every(crate::environment::TICK)
                    .map(|now| Message::Environment(crate::environment::EnvironmentMsg::Tick(now))),
            );
        }
        if self.perf.reduced() {
            subs.push(
                iced::time::every(perf::RECHECK).map(|_| Message::Perf(perf::PerfMsg::Recheck)),
            );
        }
        if self.scripts.running {
            // Elapsed time and the open page move on.
            subs.push(
                iced::time::every(SCRIPT_TICK)
                    .map(|_| Message::Script(crate::conversation::script::ScriptMsg::Tick)),
            );
        }
        if self.workbench.dragging() {
            subs.push(iced::event::listen_raw(divider_end));
        }
        if let Link::Live(live) = &self.link {
            subs.push(Subscription::run_with(live.clone(), live::feed));
        }
        Subscription::batch(subs)
    }
}

/// The release that ends a divider drag, seen even when a layer gates the dock.
fn divider_end(
    event: iced::Event,
    _status: iced::event::Status,
    _window: window::Id,
) -> Option<Message> {
    matches!(
        event,
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
            iced::mouse::Button::Left
        )) | iced::Event::Window(window::Event::Unfocused)
    )
    .then_some(Message::DividerReleased)
}

pub(crate) fn key_event(
    event: iced::Event,
    status: iced::event::Status,
    _window: window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Keyboard(event) if keys::relevant(&event, status) => {
            Some(Message::Key(event, status))
        }
        _ => None,
    }
}
