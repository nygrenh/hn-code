//! Runs `/files` and `/more`.
use crate::prelude::*;

use client_present::ScratchStep;
use client_state::re_exports::Timestamp;
use client_state::view::{Intent, IntentId, IntentStatus};

use super::super::files::Files;
use super::super::render::RenderMsg;
use super::Ui;

impl Ui<'_> {
    pub(super) async fn open_files(&mut self, path: &str) -> Result<(), Error> {
        let snapshot = self.client.handle().snapshot();
        let chunk = snapshot
            .connection(self.master)
            .and_then(|connection| connection.max_blob_chunk);
        let Some(chunk) = chunk else {
            let text = "Scratch files can be read once hn-code is connected.";
            return self.send(RenderMsg::Notice(text.to_owned())).await;
        };
        let mut files = Files::new(self.session, path, chunk);
        let step = files.start();
        self.files = Some(files);
        self.files_step(step).await
    }

    pub(super) async fn more_files(&mut self) -> Result<(), Error> {
        if self.files.as_ref().is_some_and(Files::is_reading) {
            return self.notice("Still reading").await;
        }
        match self.files.as_mut().map(Files::more) {
            Some(Some(step)) => self.files_step(step).await,
            Some(None) => self.notice("There is nothing more to show").await,
            None => self.notice("Type /files first").await,
        }
    }

    async fn notice(&self, text: &str) -> Result<(), Error> {
        self.send(RenderMsg::Notice(text.to_owned())).await
    }

    /// Sends the next read, or prints what arrived.
    async fn files_step(&mut self, step: ScratchStep) -> Result<(), Error> {
        let clock = self.clock;
        let Some(files) = &mut self.files else {
            return Ok(());
        };
        let lines = match step {
            ScratchStep::Read(read) => match self.client.handle().intent(Intent::Read(read)) {
                Ok(id) => {
                    files.sent(id);
                    return Ok(());
                }
                Err(error) => {
                    files.unsent();
                    vec![format!("not sent: {}", error.message())]
                }
            },
            ScratchStep::Done => {
                let now = Timestamp::now()
                    .map_err(|error| cli_err!(Runtime, "the system clock cannot be read", error))?;
                files.lines(now, clock.offset())
            }
            ScratchStep::Failed(failure) => vec![files.failure(&failure)],
        };
        for line in lines {
            self.send(RenderMsg::Notice(line)).await?;
        }
        Ok(())
    }

    /// Takes the answer to the files read in flight, if `id` is it.
    pub(in crate::tui) async fn on_files(
        &mut self,
        id: IntentId,
        status: &IntentStatus,
    ) -> Result<(), Error> {
        match self
            .files
            .as_mut()
            .and_then(|files| files.settle(id, status))
        {
            Some(step) => self.files_step(step).await,
            None => Ok(()),
        }
    }

    /// Gives up on a files read whose answer may have been missed.
    pub(in crate::tui) async fn missed_files(&mut self) -> Result<(), Error> {
        match self.files.as_mut().and_then(Files::missed) {
            Some(step) => self.files_step(step).await,
            None => Ok(()),
        }
    }
}
