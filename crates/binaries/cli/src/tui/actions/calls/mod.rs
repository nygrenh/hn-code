//! The calls panel's keys and reads.
use crate::prelude::*;

use std::time::Instant;

use client_state::view::{Intent, IntentId, IntentStatus, ReadRequest, SessionView};
use tui_inline::CallsAction;

use super::super::Ui;
use super::super::calls::{Calls, SourceStep, neighbour};
use super::super::render::RenderMsg;

impl Ui<'_> {
    /// Opens the calls of the newest script, or closes the panel.
    pub(in crate::tui) async fn toggle_calls(&mut self) -> Result<(), Error> {
        if self.calls.is_some() {
            return self.close_calls().await;
        }
        let snapshot = self.client.handle().snapshot();
        let newest = snapshot
            .session(self.session)
            .and_then(|view| neighbour(view, None, false));
        match newest {
            Some(script) => {
                self.calls = Some(Calls::new(self.session, script));
                self.paint().await
            }
            None => {
                let text = String::from("no script in this conversation yet");
                self.send(RenderMsg::Notice(text)).await
            }
        }
    }

    pub(in crate::tui) async fn close_calls(&mut self) -> Result<(), Error> {
        self.calls = None;
        self.send(RenderMsg::Calls(None)).await
    }

    pub(super) async fn on_calls_key(&mut self, action: CallsAction) -> Result<(), Error> {
        let snapshot = self.client.handle().snapshot();
        let view = snapshot.session(self.session).cloned();
        let (Some(calls), Some(view)) = (&mut self.calls, view.as_deref()) else {
            return Ok(());
        };
        match action {
            CallsAction::Earlier => calls.earlier(),
            CallsAction::Later => calls.later(),
            CallsAction::PreviousScript | CallsAction::NextScript => {
                let later = action == CallsAction::NextScript;
                if let Some(script) = neighbour(view, Some(calls.script()), later) {
                    *calls = Calls::new(self.session, script);
                }
            }
            CallsAction::PrintSource => {
                let chunk = snapshot
                    .connection(self.master)
                    .and_then(|connection| connection.max_blob_chunk);
                let step = calls.print(view, self.session, chunk);
                self.source_step(step).await?;
            }
            CallsAction::Reload => calls.reload(),
            _ => return self.close_calls().await,
        }
        self.paint().await
    }

    /// Reads the page on screen when it is missing or behind.
    pub(in crate::tui) fn follow_calls(&mut self, view: &SessionView) {
        let due = self
            .calls
            .as_mut()
            .and_then(|calls| calls.due(view, Instant::now()));
        if let Some(read) = due {
            let sent = self.read(read);
            if let Some(calls) = &mut self.calls {
                calls.sent(sent);
            }
        }
    }

    fn read(&self, read: ReadRequest) -> Option<IntentId> {
        self.client.handle().intent(Intent::Read(read)).ok()
    }

    /// Takes the answer to a panel read, if `id` is one.
    pub(in crate::tui) async fn on_calls(
        &mut self,
        id: IntentId,
        status: &IntentStatus,
    ) -> Result<(), Error> {
        let Some(calls) = &mut self.calls else {
            return Ok(());
        };
        if calls.observe(id, status) {
            return Ok(());
        }
        let step = calls.observe_source(id, status);
        self.source_step(step).await
    }

    async fn source_step(&mut self, step: Option<SourceStep>) -> Result<(), Error> {
        let text = match step {
            None => return Ok(()),
            Some(SourceStep::Print(source)) => source,
            Some(SourceStep::Unavailable) => {
                String::from("the complete script could not be read; press s to try again")
            }
            Some(SourceStep::Read(read)) => {
                let sent = self.read(read);
                if let Some(calls) = &mut self.calls {
                    calls.source_sent(sent);
                }
                if sent.is_some() {
                    return Ok(());
                }
                String::from("the complete script could not be read; press s to try again")
            }
        };
        self.send(RenderMsg::Notice(text)).await
    }
}
