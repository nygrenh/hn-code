//! Opens a clicked transcript link in the system browser.
use crate::prelude::*;

use std::process::Command;
use std::sync::Arc;

use iced::Task;

use crate::app::Message;

/// The command that opens `url`; no shell sees it.
fn opener(url: &str) -> Command {
    let mut command = if cfg!(windows) {
        let mut command = Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else if cfg!(target_os = "macos") {
        Command::new("open")
    } else {
        Command::new("xdg-open")
    };
    command.arg(url);
    command
}

fn spawn(url: &str) -> Result<(), Arc<Error>> {
    let mut child = opener(url)
        .spawn()
        .map_err(|error| Arc::new(gui_err!(LocalState, "browser could not be started", error)))?;
    // Reaped off the pool; some openers outlive the call.
    drop(std::thread::spawn(move || child.wait()));
    Ok(())
}

/// Opens `url` if it is a web address; anything else is ignored.
pub(crate) fn open(url: String) -> Task<Message> {
    if !crate::ui::openable(&url) {
        return Task::none();
    }
    Task::perform(
        async move {
            tokio::task::spawn_blocking(move || spawn(&url))
                .await
                .unwrap_or_else(|error| {
                    Err(Arc::new(gui_err!(
                        LocalState,
                        "desktop task stopped",
                        error
                    )))
                })
        },
        Message::LinkOpened,
    )
}
