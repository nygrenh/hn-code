//! Desktop notifications through the freedesktop `notify-send` tool, best effort.
use crate::prelude::*;

use std::collections::HashMap;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use client_state::re_exports::SessionId;
use client_state::view::Q;
use iced::Task;

use crate::app::Message;

use super::FeedbackMsg;

#[cfg(test)]
mod tests;

/// How long `notify-send` may run before it is killed.
const DEADLINE: Duration = Duration::from_secs(5);
/// How often a running `notify-send` is polled.
const POLL: Duration = Duration::from_millis(50);
/// Minimum gap between rate-limited alerts of one session.
const GAP: Duration = Duration::from_secs(30);

/// One alert for a session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Alert {
    pub(crate) session: Q<SessionId>,
    pub(crate) text: String,
    /// Whether the per-session rate limit applies; approvals are never limited.
    pub(crate) limited: bool,
}

/// Queued alerts, the last notification id and send time per session.
#[derive(Debug, Default)]
pub(crate) struct Desk {
    queued: Vec<Alert>,
    ids: HashMap<Q<SessionId>, u32>,
    sent: HashMap<Q<SessionId>, Instant>,
}

impl Desk {
    /// Queues `alert` unless the rate limit drops it.
    pub(crate) fn push(&mut self, alert: Alert, now: Instant) {
        self.sent
            .retain(|_, at| now.saturating_duration_since(*at) < GAP);
        if alert.limited {
            if self.sent.contains_key(&alert.session) {
                return;
            }
            self.sent.insert(alert.session, now);
        }
        self.queued.push(alert);
    }

    /// The queued alerts with the id each should replace.
    pub(crate) fn take(&mut self) -> Vec<(Alert, Option<u32>)> {
        std::mem::take(&mut self.queued)
            .into_iter()
            .map(|alert| {
                let id = self.ids.get(&alert.session).copied();
                (alert, id)
            })
            .collect()
    }

    /// Records the id a shown notification got.
    pub(crate) fn remember(&mut self, session: Q<SessionId>, id: Option<u32>) {
        match id {
            Some(id) => {
                self.ids.insert(session, id);
            }
            None => {
                self.ids.remove(&session);
            }
        }
    }
}

/// The command that shows `body`; with `ids` it prints the new id and may replace `replace`.
pub(crate) fn command(body: &str, ids: bool, replace: Option<u32>) -> Command {
    let mut cmd = Command::new("notify-send");
    cmd.arg("--app-name=hn-code");
    if ids {
        cmd.arg("--print-id");
        if let Some(id) = replace {
            cmd.arg(format!("--replace-id={id}"));
        }
    }
    cmd.args(["--", "hn-code", body])
        .stdin(Stdio::null())
        .stdout(if ids { Stdio::piped() } else { Stdio::null() })
        .stderr(Stdio::null());
    cmd
}

/// Shows `alert` off the executor, replacing `replace`; failures are logged, never shown.
pub(crate) fn send(alert: Alert, replace: Option<u32>) -> Task<Message> {
    Task::perform(
        async move {
            let text = alert.text.clone();
            let id = match tokio::task::spawn_blocking(move || show(&text, replace)).await {
                Ok(Ok(id)) => id,
                Ok(Err(error)) => {
                    tracing::debug!(%error, "desktop notification not shown");
                    None
                }
                Err(error) => {
                    tracing::warn!(%error, "desktop notification task failed");
                    None
                }
            };
            (alert.session, id)
        },
        |(session, id)| Message::Feedback(FeedbackMsg::Notified(session, id)),
    )
}

/// Shows `body`, falling back to a plain send when `--print-id` is unsupported.
fn show(body: &str, replace: Option<u32>) -> Result<Option<u32>, Error> {
    match run(body, true, replace) {
        Ok(id) => Ok(id),
        Err(_) => run(body, false, None),
    }
}

/// Runs `notify-send` with a bounded wait; a hung one is killed and reaped.
fn run(body: &str, ids: bool, replace: Option<u32>) -> Result<Option<u32>, Error> {
    let mut child = command(body, ids, replace)
        .spawn()
        .map_err(|error| gui_err!(Runtime, "notify-send did not start", error))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(printed_id(&mut child)),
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

/// The id `notify-send --print-id` wrote, if any.
fn printed_id(child: &mut std::process::Child) -> Option<u32> {
    let mut text = String::new();
    child
        .stdout
        .take()?
        .take(32)
        .read_to_string(&mut text)
        .ok()?;
    text.trim().parse().ok()
}
