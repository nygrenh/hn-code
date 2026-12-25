//! The inline UI: committer, live region and composer over one backend.
use crate::prelude::*;

use std::time::Instant;

use client_state::view::SessionView;

use crate::approval::{ApprovalPrompt, ApprovalRequest, PromptAction, PromptKey};
use crate::backend::TerminalBackend;
use crate::calls::CallsPanel;
use crate::choice::ChoicePrompt;
use crate::committer::Committer;
use crate::composer::{Composer, ComposerKey};
use crate::guard::RESTORE_SEQUENCE;
use crate::live::{Focus, LiveRegion};
use crate::plan::{PlanAction, PlanPrompt, PlanRequest};
use crate::queue::QueuePanel;
use crate::quiet::{Answers, Hold, Subject, Typing};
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

/// Whether [`InlineTerminal::bell`] rings the terminal bell.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum BellPolicy {
    /// Write BEL.
    #[default]
    Ring,
    /// Stay silent.
    Off,
}

/// Inline UI options.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct InlineOptions {
    resize: ResizePolicy,
    bell: BellPolicy,
}

impl InlineOptions {
    /// Defaults: repaint on resize, ring the bell.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the bell policy.
    #[must_use]
    pub const fn with_bell(mut self, bell: BellPolicy) -> Self {
        self.bell = bell;
        self
    }

    /// The bell policy.
    pub const fn bell(&self) -> BellPolicy {
        self.bell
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
    prompt: Option<ApprovalPrompt>,
    choice: Option<ChoicePrompt>,
    plan: Option<PlanPrompt>,
    queue: Option<QueuePanel>,
    calls: Option<CallsPanel>,
    notices: Vec<Row>,
    /// The wait of the question that has the keys.
    hold: Option<Hold>,
    clock: Box<dyn Fn() -> Instant + Send>,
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
            prompt: None,
            choice: None,
            plan: None,
            queue: None,
            calls: None,
            notices: Vec::new(),
            hold: None,
            clock: Box::new(Instant::now),
            finished: false,
        })
    }

    /// Reads the time from `clock` instead of the system.
    #[must_use]
    pub fn with_clock(mut self, clock: impl Fn() -> Instant + Send + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    /// What the keys would answer now.
    fn subject(&self) -> Option<Subject> {
        if let Some(prompt) = &self.prompt {
            let request = prompt.request();
            return Some(Subject::Approval {
                id: request.approval(),
                readable: !request.unseen(),
            });
        }
        self.choice.clone().map(|prompt| Subject::Choice {
            prompt,
            panel: self.panel_open(),
        })
    }

    fn panel_open(&self) -> bool {
        self.calls.is_some() || self.queue.as_ref().is_some_and(QueuePanel::focused)
    }

    /// Starts the wait over when another question has the keys.
    fn follow_question(&mut self) {
        let plan = self.plan.as_ref().filter(|plan| plan.focused());
        let writing = plan.is_none_or(PlanPrompt::editing_note) && !self.panel_open();
        let typing = if writing {
            Typing::Kept
        } else {
            Typing::Dropped
        };
        self.hold = Hold::follow(self.hold.take(), self.subject(), typing);
    }

    /// Where `key` goes when the question does not take keys yet. Text goes on to what was
    /// being written; Enter sends nothing.
    fn hold_key(&mut self, key: &ComposerKey) -> Option<Typing> {
        self.follow_question();
        let typing = self.hold.as_mut()?.press((self.clock)())?;
        if typing == Typing::Kept && *key != ComposerKey::Submit {
            match self.plan.as_mut().filter(|plan| plan.editing_note()) {
                Some(plan) => {
                    plan.apply(PromptKey::Key(key.clone()));
                }
                None => {
                    self.composer.apply(key.clone());
                }
            }
        }
        Some(typing)
    }

    /// When the question on screen takes keys, if none is pressed before; draw again then.
    pub fn opens_at(&self) -> Option<Instant> {
        let answerable =
            self.prompt.is_some() || self.choice.as_ref().is_some_and(ChoicePrompt::has_choices);
        let hold = self.hold.as_ref().filter(|_| answerable)?;
        hold.opens_at()
    }

    /// The input composer.
    pub const fn composer(&self) -> &Composer {
        &self.composer
    }

    /// The input composer, for applying keys.
    pub const fn composer_mut(&mut self) -> &mut Composer {
        &mut self.composer
    }

    /// Shows `request` in place of the composer, or the composer again for
    /// `None`. The same approval keeps its prompt state.
    pub fn set_approval(&mut self, request: Option<ApprovalRequest>) {
        match (request, &mut self.prompt) {
            (Some(request), Some(prompt)) if prompt.request().approval() == request.approval() => {
                if prompt.request() != &request && !prompt.sent() && !prompt.editing_reason() {
                    prompt.replace(request);
                }
            }
            (request, slot) => *slot = request.map(ApprovalPrompt::new),
        }
        self.follow_question();
    }

    /// The approval prompt, while one is shown.
    pub const fn prompt(&self) -> Option<&ApprovalPrompt> {
        self.prompt.as_ref()
    }

    /// Applies `key` to the approval prompt; [`PromptAction::Unhandled`] when
    /// none is shown or the prompt does not use the key.
    ///
    /// Until the keyboard was quiet for [`QUIET`](crate::QUIET) no key answers: text goes on
    /// to what was being written when the prompt appeared.
    pub fn prompt_key(&mut self, key: PromptKey) -> PromptAction {
        if self.prompt.is_some()
            && let PromptKey::Key(key) = &key
            && let Some(typing) = self.hold_key(key)
        {
            let browsing = self.prompt.as_mut().filter(|_| typing == Typing::Dropped);
            return browsing.map_or(PromptAction::Edited, |prompt| prompt.browse(key));
        }
        self.prompt
            .as_mut()
            .map_or(PromptAction::Unhandled, |prompt| prompt.apply(key))
    }

    /// Shows `choice` in place of the composer, or removes it. An approval
    /// prompt takes precedence while both are set.
    pub fn set_choice(&mut self, choice: Option<ChoicePrompt>) {
        self.choice = choice;
        self.follow_question();
    }

    /// The choice `key` picks in the one-key question, which waits for a quiet keyboard as
    /// [`Self::prompt_key`] does.
    pub fn choice_key(&mut self, key: &ComposerKey) -> Option<char> {
        if self.choice.is_none() || self.hold_key(key).is_some() {
            return None;
        }
        self.choice.as_ref()?.apply(key)
    }

    /// The one-key question, while one is set.
    pub const fn choice(&self) -> Option<&ChoicePrompt> {
        self.choice.as_ref()
    }

    /// Asks about the plan of `request`, or stops asking. The same plan keeps its note. An
    /// approval prompt and a one-key question take precedence.
    pub fn set_plan(&mut self, request: Option<PlanRequest>) {
        match (request, &mut self.plan) {
            (Some(request), Some(prompt)) if prompt.request().plan() == request.plan() => {
                prompt.update(request);
            }
            (request, slot) => *slot = request.map(PlanPrompt::new),
        }
    }

    /// The plan's question, while there is one.
    pub const fn plan(&self) -> Option<&PlanPrompt> {
        self.plan.as_ref()
    }

    /// Moves the keys to the plan's question; `false` when there is none on screen.
    pub fn focus_plan(&mut self) -> bool {
        match &mut self.plan {
            Some(plan) if self.prompt.is_none() && self.choice.is_none() => {
                plan.focus();
                true
            }
            Some(_) | None => false,
        }
    }

    /// Applies `key` to the plan's question; [`PlanAction::Unhandled`] when it does not have
    /// the keys or does not use this one.
    pub fn plan_key(&mut self, key: PromptKey) -> PlanAction {
        self.plan
            .as_mut()
            .map_or(PlanAction::Unhandled, |plan| plan.apply(key))
    }

    /// Shows `panel` between the transcript tail and the status line, or hides
    /// it. An empty panel takes no rows.
    pub fn set_queue(&mut self, panel: Option<QueuePanel>) {
        self.queue = panel;
    }

    /// The queue panel, while shown.
    pub const fn queue(&self) -> Option<&QueuePanel> {
        self.queue.as_ref()
    }

    /// The queue panel, for refreshing it and applying keys.
    pub const fn queue_mut(&mut self) -> Option<&mut QueuePanel> {
        self.queue.as_mut()
    }

    /// Shows `panel` where the queue panel goes, or gives the place back to it.
    pub fn set_calls(&mut self, panel: Option<CallsPanel>) {
        self.calls = panel;
    }

    /// The calls panel, while shown.
    pub const fn calls(&self) -> Option<&CallsPanel> {
        self.calls.as_ref()
    }

    /// Rings the terminal bell unless [`BellPolicy::Off`]. BEL moves nothing,
    /// so the live region stays intact.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`] when the write fails.
    pub fn bell(&mut self) -> Result<(), Error> {
        match self.options.bell {
            BellPolicy::Ring => self.backend.write_frame(b"\x07"),
            BellPolicy::Off => Ok(()),
        }
    }

    /// The live region, for the status line.
    pub const fn live_mut(&mut self) -> &mut LiveRegion {
        &mut self.live
    }

    /// The committer, to set what its footers mention.
    pub const fn committer_mut(&mut self) -> &mut Committer {
        &mut self.committer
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
        self.follow_question();
        let now = (self.clock)();
        let hold = self.hold.as_mut();
        let answers = hold.map_or(Answers::Now, |hold| hold.answers(now));
        if let Some(prompt) = &mut self.prompt {
            prompt.settle(size.cols(), size.max_live_rows(), answers);
        }
        let focus = match (&self.prompt, &self.choice, &self.plan) {
            (Some(prompt), ..) => Focus::Prompt(prompt, answers),
            (None, Some(choice), _) => Focus::Choice(choice, answers),
            (None, None, Some(plan)) => Focus::Plan(plan, &self.composer),
            (None, None, None) => Focus::Composer(&self.composer),
        };
        let room = self.live.focus_budget(size, focus);
        // The panel gets at most half of the rows the input and status leave.
        let panel = match (&self.calls, &self.queue) {
            (Some(calls), _) => calls.layout(size.cols(), room / 2),
            (None, Some(queue)) => queue.layout(size.cols(), room / 2),
            (None, None) => Vec::new(),
        };
        let budget = room - panel.len();
        let advance = self
            .committer
            .advance(view, WrapWidth::Columns(size.cols()), budget);
        let (clear, mut history, tail) = advance.into_parts();
        history.splice(0..0, std::mem::take(&mut self.notices));
        let frame = self.live.layout_panel(size, &tail, &panel, focus);
        if let Some(bytes) = self.screen.paint(clear, &history, &frame) {
            self.backend
                .write_frame(bytes.as_bytes())
                .inspect_err(|_| {
                    self.screen.invalidate();
                })?;
        }
        // Writing may have taken long, and only now can the question be read.
        if let Some(hold) = &mut self.hold {
            hold.seen((self.clock)());
        }
        Ok(())
    }

    /// Erases the live region before the process stops (Ctrl-Z); the next draw
    /// starts a fresh live region at the cursor. Committed history is kept.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`] when the write fails; the live region may stay visible.
    pub fn suspend(&mut self) -> Result<(), Error> {
        if let Some(hold) = &mut self.hold {
            hold.hide();
        }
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
            .field("prompt", &self.prompt.as_ref().map(ApprovalPrompt::request))
            .field("choice", &self.choice.as_ref().map(ChoicePrompt::question))
            .field("plan", &self.plan.as_ref().map(PlanPrompt::request))
            .field("queue", &self.queue)
            .field("calls", &self.calls)
            .finish_non_exhaustive()
    }
}
