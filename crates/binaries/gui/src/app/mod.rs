//! The iced application: state, startup and subscriptions.
use crate::prelude::*;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

use client_state::re_exports::{BlockId, ProjectId, SessionId};
use client_state::view::Q;
use iced::widget::text_editor;
use iced::{Size, Subscription, Theme, keyboard, window};

use crate::anim::ease_in_out;
use crate::args::{Content, Options};
use crate::dock::{Node, Pane, Panes, SplitId};
use crate::layouts::Layout;
use crate::model::Model;
use crate::palette::{Cmd, PaletteMsg, PaletteState};
use crate::persist::{self, UiState};
use crate::session_ui::SessionUi;
use crate::settings::{self, Modal, Settings, SettingsMsg};
use crate::theme::Pal;
use crate::ui::Look;
use crate::{config, demo};

pub(crate) use message::Message;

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
    pub(crate) model: Model,
    pub(crate) active: Option<Q<SessionId>>,
    pub(crate) session_ui: HashMap<Q<SessionId>, SessionUi>,
    pub(crate) input: text_editor::Content,
    pub(crate) follow: bool,
    pub(crate) scroll: f32,
    pub(crate) restore: bool,
    pub(crate) collapsed: HashSet<Q<ProjectId>>,
    pub(crate) search: String,
    pub(crate) toggled: HashSet<(Q<SessionId>, BlockId)>,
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
}

impl std::fmt::Debug for App {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("App")
            .field("active", &self.active)
            .field("active_pane", &self.active_pane)
            .field("shown", &self.shown)
            .finish_non_exhaustive()
    }
}

impl App {
    /// A shell over `model` restored from `state`.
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
            model,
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
        Subscription::batch(subs)
    }
}

/// Opens the main window and blocks until it closes.
///
/// Loads UI state from the client config directory first (lenient: problems become a notice).
///
/// # Errors
/// [`ErrorKind::Window`] when the executor, window or graphics context cannot be created;
/// [`ErrorKind::LocalState`] when `--demo` content cannot be built.
pub(crate) fn run(options: Options) -> Result<(), Error> {
    let state_path =
        config::config_dir(options.config_dir.as_deref()).map(|dir| config::state_path(&dir));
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
    let boot = move || {
        let mut app = App::new(
            model.clone(),
            state.clone(),
            system_dark,
            state_path.clone(),
        );
        app.notice.clone_from(&notice);
        app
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
