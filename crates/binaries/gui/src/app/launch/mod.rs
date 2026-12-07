//! Startup: loads UI state, builds the model and runs the window.
use crate::prelude::*;

use iced::{Size, Task};

use crate::args::{Content, Options};
use crate::live;
use crate::model::Model;
use crate::persist;
use crate::settings;
use crate::{config, demo};

use super::{App, Link, Message, TITLE};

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
    let clock = crate::connection::Clock::read();
    let content = options.content;
    let boot = move || {
        let mut app = App::new(
            model.clone(),
            state.clone(),
            system_dark,
            state_path.clone(),
        );
        app.notice.clone_from(&notice);
        app.clock = clock;
        std::sync::Arc::make_mut(&mut app.model).label_sessions(clock.offset);
        if matches!(content, Content::Live) {
            app.connection.local_data_dir = std::env::var_os("HN_CODE_DATA_DIR")
                .filter(|value| !value.is_empty())
                .map(std::path::PathBuf::from)
                .or_else(|| process_base::default_master_data_dir().ok());
        }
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
                let reason = "no config directory: set HN_CODE_CONFIG_DIR or --config-dir";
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
