//! The reads behind the page, and what becomes of them.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_present::{ScratchOpen, ScratchStep, scripts_ended};
use client_state::view::{
    Intent, IntentFailure, IntentId, IntentStatus, ScratchContents, ScratchKind,
};
use iced::Task;

use crate::app::{App, Message};
use crate::ui::Viewed;

use super::{FIRST, FileText, FilesMsg, FilesPage, MOST, held};

impl App {
    pub(crate) fn files_update(&mut self, message: FilesMsg) -> Task<Message> {
        if let FilesMsg::Open(session, place) = message {
            if self.layers.files().is_none() {
                let mut page = FilesPage::new(session, place);
                page.ended = self.scripts_ended(&page);
                self.layers.set_files(Some(page));
                self.files_read();
            }
            return Task::none();
        }
        let Some(page) = self.layers.files_mut() else {
            return Task::none();
        };
        match message {
            FilesMsg::Open(..) => {}
            FilesMsg::Go(path, kind) => return self.files_go(path, kind),
            FilesMsg::Up => {
                let folder = page.open.path().rsplit_once('/');
                let folder = folder.map_or("", |(folder, _)| folder).to_owned();
                return self.files_go(folder, ScratchKind::Folder);
            }
            FilesMsg::Refresh => self.files_read(),
            FilesMsg::More => {
                if page.reading.is_none() && page.has_more() {
                    let shown = page.contents().map_or(0, |contents| held(contents));
                    // Twice as much each time, as far as the page goes.
                    let more = shown.max(FIRST).min(MOST.saturating_sub(shown));
                    let step = page.open.more(more);
                    self.files_step(step);
                }
            }
            FilesMsg::Scrolled(viewed) => page.viewed = viewed,
            FilesMsg::Laid(text) => {
                // The file or the window may have changed since.
                let wanted = page.laying.as_ref();
                if wanted.is_some_and(|(contents, columns)| text.is_of(contents, *columns)) {
                    page.text = Some(text);
                    page.laying = None;
                }
            }
        }
        Task::none()
    }

    fn files_go(&mut self, path: String, kind: ScratchKind) -> Task<Message> {
        if let Some(page) = self.layers.files_mut() {
            page.open = ScratchOpen::new(page.open.session(), path, kind, 1, FIRST);
            page.from_plan = false;
            page.reading = None;
            page.failure = None;
            page.text = None;
            page.laying = None;
            page.viewed = Viewed::default();
            page.opened = page.opened.wrapping_add(1);
            self.files_read();
        }
        // The pressed row is gone.
        iced::widget::operation::focus(super::view::REFRESH_ID)
    }

    /// Reads the opened path from its start, in place of a read under way.
    fn files_read(&mut self) {
        let Some(page) = self.layers.files() else {
            return;
        };
        let chunk = self.edit_chunk(page.open.session());
        let Some(page) = self.layers.files_mut() else {
            return;
        };
        page.reading = None;
        page.outdated = false;
        page.open.cancel();
        let step = match chunk {
            Some(chunk) => {
                page.open.set_chunk(chunk);
                page.open.start()
            }
            None => ScratchStep::Failed(IntentFailure::NotConnected),
        };
        self.files_step(step);
    }

    fn files_step(&mut self, step: ScratchStep) {
        let (reading, failure) = match step {
            ScratchStep::Read(read) => match self.try_submit(Intent::Read(read)) {
                Ok(id) => (Some(id), None),
                Err(_unsent) => (None, Some(IntentFailure::NotConnected)),
            },
            ScratchStep::Done => (None, None),
            ScratchStep::Failed(failure) => (None, Some(failure)),
        };
        let Some(page) = self.layers.files_mut() else {
            return;
        };
        if reading.is_none() {
            page.open.cancel();
        }
        page.reading = reading;
        page.failure = failure;
        if reading.is_none() && page.failure.is_none() && page.outdated {
            self.files_read();
        }
    }

    /// Takes what became of the read in flight; answers to other reads do not count.
    pub(crate) fn files_observe(&mut self, id: IntentId, status: &IntentStatus) {
        let step = self
            .layers
            .files_mut()
            .filter(|page| page.reading == Some(id))
            .and_then(|page| page.open.settle(status));
        if let Some(step) = step {
            self.files_step(step);
        }
    }

    /// Gives up on a read whose answer may be among missed events, or will not come.
    pub(crate) fn files_missed(&mut self) {
        if let Some(id) = self.layers.files().and_then(|page| page.reading) {
            self.files_observe(id, &IntentStatus::Failed(IntentFailure::ConnectionLost));
        }
    }

    fn scripts_ended(&self, page: &FilesPage) -> Option<(client_state::re_exports::TurnId, usize)> {
        scripts_ended(self.model.transcript(page.open.session())?)
    }

    /// Reads the open page again when a script has ended.
    pub(crate) fn files_snapshot(&mut self) {
        let Some(page) = self.layers.files() else {
            return;
        };
        let ended = self.scripts_ended(page);
        let Some(page) = self.layers.files_mut() else {
            return;
        };
        if ended.is_none() || page.ended == ended {
            return;
        }
        let first = page.ended.is_none();
        page.ended = ended;
        if first {
            return;
        }
        if page.reading.is_some() {
            page.outdated = true;
        } else {
            self.files_read();
        }
    }

    /// The file to lay out and for how many columns, unless that is done or under way.
    pub(crate) fn files_unlaid(&self) -> Option<(Arc<ScratchContents>, usize)> {
        let page = self.layers.files()?;
        let contents = page.contents()?;
        let columns = super::view::columns(self.view_ctx());
        let laid = page
            .text
            .as_ref()
            .is_some_and(|text| text.is_of(contents, columns));
        let laying = page
            .laying
            .as_ref()
            .is_some_and(|(laying, wide)| *wide == columns && Arc::ptr_eq(laying, contents));
        (!laid && !laying).then(|| (Arc::clone(contents), columns))
    }

    /// Lays a new file out, and the shown one again after its width changed.
    pub(crate) fn files_lay(&mut self) -> Task<Message> {
        let Some((contents, columns)) = self.files_unlaid() else {
            return Task::none();
        };
        if let Some(page) = self.layers.files_mut() {
            page.laying = Some((Arc::clone(&contents), columns));
        }
        Task::perform(
            async move {
                let lay = move || Arc::new(FileText::new(contents, columns));
                tokio::task::spawn_blocking(lay).await.ok()
            },
            |text| text.map_or(Message::Noop, |text| Message::Files(FilesMsg::Laid(text))),
        )
    }
}
