//! Moving between steps.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::{Effect, Mode, Outcome, Wizard};
use crate::widget::Widget;

/// What to do after entering a step.
enum Follow {
    Stay,
    Advance,
}

impl Wizard {
    /// Enters the next step after `after` (the first step for `None`) that is
    /// not skipped, recording the answer of skipped single-item lists. Completes
    /// the wizard when no step is left.
    pub(super) fn advance_from(&mut self, after: Option<usize>) {
        let mut index = after.map_or(0, |after| after + 1);
        while let Some(step) = self.steps.get(index) {
            if !step.is_skipped() {
                break;
            }
            if let Some(answer) = step.auto_answer() {
                let id = step.id.clone();
                self.answers.insert(&id, answer);
                // An automatic answer can change which later steps apply.
                self.apply_rule();
            }
            index += 1;
        }
        if index >= self.steps.len() {
            self.outcome = Some(Outcome::Completed);
            return;
        }
        if matches!(self.enter(index), Follow::Advance) {
            self.history.clear();
            self.editing_from = None;
            self.advance_from(Some(index));
        }
    }

    fn enter(&mut self, index: usize) -> Follow {
        self.current = index;
        let sections = self.review_rows().len();
        let Some(step) = self.steps.get_mut(index) else {
            return Follow::Stay;
        };
        step.error = None;
        let id = step.id.clone();
        match &mut step.widget {
            Widget::Search(list) => {
                if list.take_first_request() && list.is_loading() {
                    self.effects.push(Effect::Load(id));
                }
            }
            Widget::Progress(progress) => {
                progress.reset_open();
                match progress.first_open() {
                    Some(from) => self.effects.push(Effect::Run { step: id, from }),
                    None => return Follow::Advance,
                }
            }
            Widget::Review(review) => review.focus_confirm(sections),
            Widget::Done(_) => self.history.clear(),
            _ => {}
        }
        Follow::Stay
    }

    /// Accepts the current step if it validates, then moves on or back to the
    /// review screen it was edited from.
    pub(super) fn submit(&mut self) {
        let current = self.current;
        let Some(step) = self.steps.get_mut(current) else {
            return;
        };
        let displays_only = matches!(
            step.widget,
            Widget::Review(_) | Widget::Progress(_) | Widget::Done(_)
        );
        if !displays_only {
            let Some(answer) = step.widget.answer() else {
                step.error = Some("Nothing to choose yet".to_owned());
                return;
            };
            if let Some(check) = &step.validator
                && let Err(message) = check(&self.answers, &answer)
            {
                step.error = Some(message);
                return;
            }
            step.error = None;
            let id = step.id.clone();
            self.answers.insert(&id, answer);
            self.effects.push(Effect::Answered(id));
            self.apply_rule();
        }
        if let Some(review) = self.editing_from.take() {
            self.history.pop();
            self.current = review;
            let sections = self.review_rows().len();
            if let Some(Widget::Review(widget)) = self.steps.get_mut(review).map(|s| &mut s.widget)
            {
                widget.focus_confirm(sections);
            }
            return;
        }
        self.history.push(current);
        self.advance_from(Some(current));
    }

    /// Goes back one step, or asks to cancel from the first one.
    pub(super) fn back(&mut self) {
        match self.steps.get(self.current).map(|step| &step.widget) {
            Some(Widget::Done(_)) => return,
            Some(Widget::Progress(progress)) if progress.any_running() => return,
            _ => {}
        }
        if let Some(previous) = self.history.pop() {
            self.current = previous;
            self.editing_from = None;
            if let Some(step) = self.steps.get_mut(previous) {
                step.error = None;
            }
        } else {
            self.mode = Mode::ConfirmCancel;
        }
    }

    /// Jumps from the review screen to step `target`; accepting it returns to the review.
    pub(super) fn edit(&mut self, target: usize) {
        self.history.push(self.current);
        self.editing_from = Some(self.current);
        self.current = target;
        if let Some(step) = self.steps.get_mut(target) {
            step.error = None;
        }
    }

    /// Finishes progress step `index`: its work is committed, so Back stops here.
    pub(super) fn finish_progress(&mut self, index: usize) {
        self.apply_rule();
        self.history.clear();
        self.editing_from = None;
        self.advance_from(Some(index));
    }
}
