//! Desktop notifications through the freedesktop `notify-send` tool, best effort.
use crate::prelude::*;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use iced::Task;

use crate::app::Message;

/// How long `notify-send` may run before it is killed.
const DEADLINE: Duration = Duration::from_secs(5);
/// How often a running `notify-send` is polled.
const POLL: Duration = Duration::from_millis(50);

/// The command that shows `body` as a desktop notification.
pub(crate) fn command(body: &str) -> Command {
    let mut cmd = Command::new("notify-send");
    cmd.args(["--app-name=hn-code", "--", "hn-code", body])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

/// Shows `body` off the executor; failures are logged, never shown.
pub(crate) fn send(body: String) -> Task<Message> {
    Task::perform(
        async move {
            match tokio::task::spawn_blocking(move || run(&body)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::debug!(%error, "desktop notification not shown"),
                Err(error) => tracing::warn!(%error, "desktop notification task failed"),
            }
        },
        |()| Message::Noop,
    )
}

/// Runs `notify-send` with a bounded wait; a hung one is killed and reaped.
fn run(body: &str) -> Result<(), Error> {
    let mut child = command(body)
        .spawn()
        .map_err(|error| gui_err!(Runtime, "notify-send did not start", error))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err(gui_err!(Runtime, "notify-send failed")),
            Ok(None) if start.elapsed() < DEADLINE => std::thread::sleep(POLL),
            Ok(None) => break,
            Err(error) => {
                return Err(gui_err!(
                    Runtime,
                    "notify-send could not be waited on",
                    error
                ));
            }
        }
    }
    drop(child.kill());
    drop(child.wait());
    Err(gui_err!(Runtime, "notify-send timed out"))
}
