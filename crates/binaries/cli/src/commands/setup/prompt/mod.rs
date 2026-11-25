//! Cancel-safe terminal prompts. The terminal is restored whenever a prompt ends.
use crate::prelude::*;

use std::io::{IsTerminal, Write};

use crossterm::event::{Event, EventStream, KeyCode, KeyEventKind, KeyModifiers};
use futures_util::StreamExt;
use zeroize::Zeroizing;

pub(in crate::commands) fn interactive() -> bool {
    std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::io::stderr().is_terminal()
        && std::env::var("TERM").map_or(true, |term| term != "dumb")
}

pub(super) fn require(json: bool) -> Result<(), Error> {
    if json || !interactive() {
        return Err(cli_err!(
            Usage,
            "setup requires an interactive terminal without --json; use `tau masters add` or `tau profiles add` for scripts"
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InputVisibility {
    Visible,
    Secret,
}

/// A wizard owns one event reader, including when it opens the model wizard.
/// Replacing EventStream between prompts races its background reader shutdown.
pub(super) struct Session {
    events: EventStream,
}

impl Session {
    pub(super) fn new(json: bool) -> Result<Self, Error> {
        require(json)?;
        Ok(Self {
            events: EventStream::new(),
        })
    }

    pub(super) async fn read(
        &mut self,
        prompt: &str,
        visibility: InputVisibility,
    ) -> Result<Zeroizing<String>, Error> {
        let _raw = RawMode::enter()?;
        write(prompt)?;
        let mut text = Zeroizing::new(String::with_capacity(8192));
        loop {
            let event = tokio::select! {
                event = self.events.next() => event,
                () = crate::commands::interrupted() => {
                    return Err(cli_err!(Interrupted, "setup cancelled"));
                }
            }
            .ok_or_else(|| cli_err!(Terminal, "terminal input ended"))?
            .map_err(|error| cli_err!(Terminal, "terminal cannot be read", error))?;
            let Event::Key(key) = event else { continue };
            if key.kind == KeyEventKind::Release {
                continue;
            }
            match key.code {
                KeyCode::Esc => return Err(cli_err!(Interrupted, "setup cancelled")),
                KeyCode::Char('c' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Err(cli_err!(Interrupted, "setup cancelled"));
                }
                KeyCode::Enter => {
                    write("\r\n")?;
                    return Ok(text);
                }
                KeyCode::Backspace => {
                    if text.pop().is_some() && visibility == InputVisibility::Visible {
                        write("\u{8} \u{8}")?;
                    }
                }
                KeyCode::Char(ch)
                    if !ch.is_control() && !key.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    if text.len() + ch.len_utf8() > 8192 {
                        return Err(cli_err!(Usage, "input is too long"));
                    }
                    text.push(ch);
                    if visibility == InputVisibility::Visible {
                        write(&ch.to_string())?;
                    }
                }
                _ => {}
            }
        }
    }
}

fn write(text: &str) -> Result<(), Error> {
    let mut stderr = std::io::stderr().lock();
    stderr
        .write_all(text.as_bytes())
        .and_then(|()| stderr.flush())
        .map_err(|error| cli_err!(Terminal, "terminal cannot be written", error))
}

struct RawMode;
impl RawMode {
    fn enter() -> Result<Self, Error> {
        crossterm::terminal::enable_raw_mode()
            .map_err(|error| cli_err!(Terminal, "cannot enable terminal input", error))?;
        Ok(Self)
    }
}
impl Drop for RawMode {
    fn drop(&mut self) {
        if let Err(error) = crossterm::terminal::disable_raw_mode() {
            observe_base::tracing::warn!(%error, "terminal mode could not be restored");
        }
    }
}
