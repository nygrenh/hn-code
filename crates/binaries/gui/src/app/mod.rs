//! The iced application: state, startup and subscriptions.
use crate::prelude::*;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use client_state::re_exports::{ProjectId, SessionId};
use client_state::view::{IntentId, Q};
use iced::widget::text_editor;
use iced::{Size, Subscription, Task, Theme, keyboard, window};

use crate::anim::ease_in_out;
use crate::approvals::Approvals;
use crate::args::{Content, Options};
use crate::connection::Connections;
use crate::conversation::keys::RowKey;
use crate::dock::{Node, Pane, Panes, SplitId};
use crate::layouts::Layout;
use crate::live::{self, IntentSink};
use crate::model::Model;
use crate::notify::{self, Notifier};
use crate::palette::{Cmd, PaletteMsg, PaletteState};
use crate::persist::{self, UiState};
use crate::profiles::ProfileForm;
use crate::projects::Catalog;
use crate::queue::QueueUi;
use crate::session_ui::SessionUi;
use crate::settings::{self, Modal, Settings, SettingsMsg};
use crate::theme::Pal;
use crate::ui::Look;
use crate::{config, demo};

pub(crate) use intents::{Link, Pending};
#[cfg(test)]
pub(crate) use intents::{MAX_OPEN, MAX_PENDING};
pub(crate) use message::Message;

mod composer;
mod intents;
mod keys;
mod message;
mod panes;
mod prefs;
mod update;
mod view;

/// Main window title.
pub(crate) const TITLE: &str = "Tau";
/// Most recently run palette commands remembered.
const MAX_RECENT_CMDS: usize = 8;

/// The whole GUI state.
pub(crate) struct App {
    /// The latest merged snapshot, swapped whole.
    pub(crate) model: Arc<Model>,
    /// Whether a runtime backs the window.
    pub(crate) link: Link,
    /// Where intents go; `None` without a running runtime.
    pub(crate) sink: Option<Arc<dyn IntentSink>>,
    /// Followed sessions, least recently shown first.
    pub(crate) opened: VecDeque<Q<SessionId>>,
    /// Tracked intents by id.
    pub(crate) pending: BTreeMap<IntentId, Pending>,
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
        model: Model,
        state: UiState,
        system_dark: bool,
        state_path: Option<PathBuf>,
    ) -> Self {
        let settings = state.settings;
        let dark = settings.theme.resolve(system_dark);
        let next_split = state.layout.max_id().next();
        let active = model.newest();
        Self {
            model: Arc::new(model),
            link: Link::Demo,
            sink: None,
            opened: VecDeque::new(),
            pending: BTreeMap::new(),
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

    /// Current tokens, blended mid-transition when the theme just changed.
    pub(crate) fn pal(&self) -> Pal {
        let target = self.pal_target();
        if self.theme_start.is_some() {
            self.pal_from.lerp(&target, ease_in_out(self.theme_t))
        } else {
            target
        }
    }

    /// Tokens the theme is heading to.
    pub(crate) fn pal_target(&self) -> Pal {
        Pal::themed(self.dark, self.settings.accent)
    }

    /// Colours plus the size and motion knobs.
    pub(crate) fn look(&self) -> Look {
        Look::new(self.pal(), &self.settings)
    }

    /// Blends from `from` to the current tokens, or jumps when motion is reduced.
    pub(crate) fn start_theme_fade(&mut self, from: Pal) {
        if self.settings.reduce_motion {
            self.theme_start = None;
            self.theme_t = 1.0;
        } else {
            self.pal_from = from;
            self.theme_start = Some(Instant::now());
            self.theme_t = 0.0;
        }
    }

    /// Advances the theme fade; returns whether it is still running.
    pub(crate) fn step_theme_fade(&mut self, now: Instant) -> bool {
        let Some(start) = self.theme_start else {
            return false;
        };
        let len = settings::motion(
            std::time::Duration::from_millis(300),
            self.settings.reduce_motion,
        );
        let t = now.saturating_duration_since(start).as_secs_f32() / len.as_secs_f32().max(1e-3);
        if t >= 1.0 {
            self.theme_start = None;
            self.theme_t = 1.0;
            false
        } else {
            self.theme_t = t;
            true
        }
    }

    /// Records a palette command as most recent.
    pub(crate) fn remember(&mut self, cmd: Cmd) {
        self.recent_cmds.retain(|c| *c != cmd);
        self.recent_cmds.insert(0, cmd);
        self.recent_cmds.truncate(MAX_RECENT_CMDS);
    }

    fn theme(&self) -> Theme {
        self.pal().theme()
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            keyboard::listen().map(Message::Key),
            window::close_requests().map(Message::CloseRequested),
            notify::focus_events(),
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
        if let Link::Live(live) = &self.link {
            subs.push(Subscription::run_with(live.clone(), live::feed));
        }
        Subscription::batch(subs)
    }
}

/// Opens the main window and blocks until it closes.
///
/// Loads UI state from the client config directory first (lenient: problems become a notice).
/// Without `--demo` the client runtime starts in the background over the same
/// directory's `client.db` and key store; a failure is shown, not fatal.
///
/// # Errors
/// [`ErrorKind::Window`] when the executor, window or graphics context cannot be created;
/// [`ErrorKind::LocalState`] when `--demo` content cannot be built.
pub(crate) fn run(options: Options) -> Result<(), Error> {
    let dir = config::config_dir(options.config_dir.as_deref());
    let state_path = dir.as_deref().map(config::state_path);
    let loaded = state_path.as_deref().map(persist::load).unwrap_or_default();
    for warning in &loaded.warnings {
        tracing::warn!(%warning, "ui state");
    }
    let model = match options.content {
        Content::Live => Model::default(),
        Content::Demo => demo::model()?,
    };
    let system_dark = settings::system_dark();
    let notice = loaded.warnings.first().cloned();
    let state = loaded.state;
    let content = options.content;
    let boot = move || {
        let mut app = App::new(
            model.clone(),
            state.clone(),
            system_dark,
            state_path.clone(),
        );
        app.notice.clone_from(&notice);
        let start = match (content, dir.clone()) {
            (Content::Demo, _) => Task::none(),
            (Content::Live, Some(dir)) => {
                app.link = Link::Starting;
                Task::perform(live::start(dir), |started| {
                    Message::Started(started.map_err(|error| {
                        tracing::error!(%error, "client runtime did not start");
                        error.to_string()
                    }))
                })
            }
            (Content::Live, None) => {
                let reason = "no config directory: set TAU_CONFIG_DIR or --config-dir";
                app.link = Link::Down(reason.into());
                app.notice = Some(reason.into());
                Task::none()
            }
        };
        (app, start)
    };
    iced::application(boot, App::update, App::view)
        .title(TITLE)
        .theme(App::theme)
        .subscription(App::subscription)
        .antialiasing(true)
        .exit_on_close_request(false)
        .window_size(Size::new(1280.0, 820.0))
        .run()
        .map_err(|error| gui_err!(Window, "window could not be opened", error))
}
