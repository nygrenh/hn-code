//! Startup: loads UI state, builds the model and runs the window.
use crate::prelude::*;

use crate::renderer::Backend;

use iced::{Task, window};

use crate::args::{Content, Options};
use crate::live;
use crate::model::Model;
use crate::persist;
use crate::settings;
use crate::{config, demo};

use super::feedback::AppTrouble;
use super::{App, Event, Link, LinkDown, Message, TITLE};

/// Opens the main window and blocks until it closes.
///
/// Loads UI state from the client config directory first (lenient: problems become a notice).
/// Without `--demo` the client runtime starts in the background over the same
/// directory's `client.db` and key store; a failure is shown, not fatal.
///
/// # Errors
/// [`ErrorKind::Graphics`] when the graphics context cannot be created;
/// [`ErrorKind::Window`] when the executor or window cannot be created;
/// [`ErrorKind::LocalState`] when `--demo` content cannot be built.
pub(crate) fn run(options: Options, backend: Option<Backend>) -> Result<(), Error> {
    let launched = std::time::Instant::now();
    let dir = config::config_dir(options.config_dir.as_deref());
    let state_path = dir.as_deref().map(config::state_path);
    let loaded = state_path.as_deref().map(persist::load).unwrap_or_default();
    for warning in &loaded.warnings {
        tracing::warn!(?warning, "ui state");
    }
    let model = match options.content {
        Content::Live => Model::default(),
        Content::Demo | Content::Gallery => demo::model()?,
    };
    let system_dark = settings::system_dark();
    let warnings = loaded.warnings;
    let state = loaded.state;
    let clock = crate::connection::Clock::read();
    let content = options.content;
    let boot = move || {
        let mut app = App::new(
            model.clone(),
            state.clone(),
            system_dark,
            state_path.clone(),
        );
        for warning in &warnings {
            app.report(Event::App(AppTrouble::State(warning.clone())));
        }
        app.clock = clock;
        if let Some(fallback @ (Backend::Gl | Backend::Software)) = backend {
            tracing::warn!(?fallback, "Vulkan did not work, using a fallback renderer");
            app.report(Event::App(AppTrouble::Renderer(fallback)));
        }
        if let Some(path) = dir.as_deref().map(config::logo_path) {
            let memory = persist::load_logo(&path, crate::logo::seed());
            app.logo = crate::logo::LogoHost::stored(memory, path);
        }
        app.gallery = matches!(content, Content::Gallery).then(crate::gallery::Gallery::new);
        std::sync::Arc::make_mut(&mut app.model).label_sessions(clock.offset);
        if matches!(content, Content::Demo) {
            demo::show_sample(&mut app);
        }
        if matches!(content, Content::Live) {
            app.connection.local_data_dir = config::data_dir();
        }
        let start = match (content, dir.clone()) {
            (Content::Demo | Content::Gallery, _) => Task::none(),
            (Content::Live, Some(dir)) => {
                app.link = Link::Starting;
                Task::perform(live::start(dir), |started| {
                    Message::Started(started.map_err(|error| {
                        tracing::error!(%error, "client runtime did not start");
                        std::sync::Arc::new(error)
                    }))
                })
            }
            (Content::Live, None) => {
                app.link = Link::Down(LinkDown::MissingConfig);
                app.report(Event::App(AppTrouble::Link(LinkDown::MissingConfig)));
                Task::none()
            }
        };
        app.perf.launched_at(launched);
        let watch = app.perf.watch();
        (app, Task::batch([watch, start]))
    };
    crate::fonts::install();
    iced::application(boot, App::timed_update, App::timed_view)
        .title(TITLE)
        .theme(App::theme)
        .subscription(App::subscription)
        .antialiasing(true)
        .window(window::Settings {
            size: super::viewport::DEFAULT_SIZE,
            min_size: Some(super::viewport::MIN_SIZE),
            visible: false,
            exit_on_close_request: false,
            ..window::Settings::default()
        })
        .run()
        .map_err(|error| match error {
            // iced hides the reason from the error chain, so it is logged here.
            iced::Error::GraphicsCreationFailed(cause) => {
                tracing::error!(?backend, %cause, "graphics context could not be created");
                gui_err!(Graphics, "graphics context could not be created", cause)
            }
            error => gui_err!(Window, "window could not be opened", error),
        })
}
