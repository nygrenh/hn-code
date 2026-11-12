//! The inline UI: committer, live region and composer over one backend.
use crate::prelude::*;

use client_state::view::SessionView;

use crate::backend::TerminalBackend;
use crate::committer::Committer;
use crate::composer::Composer;
use crate::guard::RESTORE_SEQUENCE;
use crate::live::LiveRegion;
use crate::screen::Screen;
use crate::text::wrap_rows;

/// What a resize does to the history already printed.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ResizePolicy {
    /// Redraw only the live region; printed history keeps its old wrapping.
    #[default]
    Repaint,
    /// Clear screen and scrollback and reprint the transcript at the new width.
    Reflow,
}

/// Inline UI options.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct InlineOptions {
    resize: ResizePolicy,
}

impl InlineOptions {
    /// Defaults: repaint on resize.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the resize policy.
    #[must_use]
    pub const fn with_resize(mut self, resize: ResizePolicy) -> Self {
        self.resize = resize;
        self
    }

    /// The resize policy.
    pub const fn resize(&self) -> ResizePolicy {
        self.resize
    }
}

/// The inline terminal UI: final transcript rows go into native scrollback once,
/// and only the live region below them is redrawn.
///
/// Every method is synchronous and writes through the backend, which may block;
/// run it on a dedicated thread or a blocking pool, never on an async worker.
/// Dropping it without [`InlineTerminal::finish`] makes a best-effort attempt
/// to erase the live region and restore cursor and attributes.
pub struct InlineTerminal<B: TerminalBackend> {
    backend: B,
    options: InlineOptions,
    screen: Screen,
    committer: Committer,
    live: LiveRegion,
    composer: Composer,
    notices: Vec<Row>,
    finished: bool,
}

impl<B: TerminalBackend> InlineTerminal<B> {
    /// Starts at the cursor's current line; nothing is drawn until [`Self::draw`].
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`] when the backend cannot report its size.
    pub fn new(backend: B, options: InlineOptions) -> Result<Self, Error> {
        let size = backend.size()?;
        Ok(Self {
            backend,
            options,
            screen: Screen::new(size),
            committer: Committer::new(),
            live: LiveRegion::new(),
            composer: Composer::new(),
            notices: Vec::new(),
            finished: false,
        })
    }

    /// The input composer.
    pub const fn composer(&self) -> &Composer {
        &self.composer
    }

    /// The input composer, for applying keys.
    pub const fn composer_mut(&mut self) -> &mut Composer {
        &mut self.composer
    }

    /// The live region, for the status line.
    pub const fn live_mut(&mut self) -> &mut LiveRegion {
        &mut self.live
    }

    /// The committer.
    pub const fn committer(&self) -> &Committer {
        &self.committer
    }

    /// The size in use.
    pub const fn size(&self) -> TermSize {
        self.screen.size()
    }

    /// The backend.
    pub const fn backend(&self) -> &B {
        &self.backend
    }

    /// Queues a line for scrollback above the live region (errors, connection
    /// changes). Notices are not part of the transcript and are not replayed.
    pub fn notice(&mut self, text: &str) {
        let width = WrapWidth::Columns(self.size().cols());
        self.notices.extend(wrap_rows(text, width, RowStyle::Dim));
    }

    /// Adopts a new terminal size; the next draw applies the resize policy.
    pub fn resize(&mut self, size: TermSize) {
        self.screen.resize(size);
        if self.options.resize == ResizePolicy::Reflow {
            self.committer.reset();
        }
    }

    /// Commits what became final in `view`, prints it and redraws the live
    /// region. `None` shows no session. Switching session or branch clears the
    /// screen and scrollback and replays the transcript.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`] when the write fails. Rows handed to the write count as
    /// printed and are never repeated; the next draw repaints the live region.
    pub fn draw(&mut self, view: Option<&SessionView>) -> Result<(), Error> {
        let size = self.size();
        let budget = self.live.tail_budget(size, &self.composer);
        let advance = self
            .committer
            .advance(view, WrapWidth::Columns(size.cols()), budget);
        let (clear, mut history, tail) = advance.into_parts();
        history.splice(0..0, std::mem::take(&mut self.notices));
        let frame = self.live.layout(size, &tail, &self.composer);
        let Some(bytes) = self.screen.paint(clear, &history, &frame) else {
            return Ok(());
        };
        self.backend.write_frame(bytes.as_bytes()).inspect_err(|_| {
            self.screen.invalidate();
        })
    }

    /// Erases the live region before the process stops (Ctrl-Z); the next draw
    /// starts a fresh live region at the cursor. Committed history is kept.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`] when the write fails; the live region may stay visible.
    pub fn suspend(&mut self) -> Result<(), Error> {
        let mut bytes = self.screen.erase();
        bytes.push_str(RESTORE_SEQUENCE);
        self.backend.write_frame(bytes.as_bytes())
    }

    /// Erases the live region and leaves the cursor below the history, with
    /// cursor and attributes restored.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`] when the write fails; the live region may stay visible.
    /// Drop does not retry.
    pub fn finish(mut self) -> Result<(), Error> {
        self.finished = true;
        let mut bytes = self.screen.erase();
        bytes.push_str(RESTORE_SEQUENCE);
        self.backend.write_frame(bytes.as_bytes())
    }
}

impl<B: TerminalBackend> Drop for InlineTerminal<B> {
    fn drop(&mut self) {
        if !self.finished {
            let mut bytes = self.screen.erase();
            bytes.push_str(RESTORE_SEQUENCE);
            // Drop cannot report; `finish` is the reporting path.
            match self.backend.write_frame(bytes.as_bytes()) {
                Ok(()) | Err(_) => {}
            }
        }
    }
}

impl<B: TerminalBackend> std::fmt::Debug for InlineTerminal<B> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("InlineTerminal")
            .field("options", &self.options)
            .field("size", &self.size())
            .field("committer", &self.committer)
            .field("composer", &self.composer)
            .finish_non_exhaustive()
    }
}
