//! Reporting results back into the wizard.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::{Adjust, Mode, Wizard};
use crate::widget::Widget;
use crate::{Answers, Done, PhaseState, SearchRow, SearchStatus, SelectItem, Step};

impl Wizard {
    fn step_mut(&mut self, id: &str) -> Option<(usize, &mut Step)> {
        self.steps
            .iter_mut()
            .enumerate()
            .find(|(_, step)| step.id.as_str() == id)
    }

    /// Installs a rule that adjusts later steps from the answers. It runs now,
    /// right after every accepted step and when a progress step finishes, so
    /// the next step is already right when the wizard enters it.
    pub fn set_rule<F>(&mut self, rule: F)
    where
        F: Fn(&Answers) -> Vec<Adjust> + Send + 'static,
    {
        self.rule = Some(super::Rule(Box::new(rule)));
        self.apply_rule();
    }

    pub(super) fn apply_rule(&mut self) {
        let Some(rule) = self.rule.take() else {
            return;
        };
        for adjust in (rule.0)(&self.answers) {
            match adjust {
                Adjust::Skip(id, skipped) => {
                    self.set_skipped(&id, skipped);
                }
                Adjust::Items(id, items) => {
                    self.set_select_items(&id, items);
                }
                Adjust::Text(id, text) => {
                    self.set_text(&id, &text);
                }
                Adjust::Total(known) => self.total_known = known,
            }
        }
        self.rule = Some(rule);
    }

    /// Skips or unskips step `id`; false when no step has that id.
    pub fn set_skipped(&mut self, id: &str, skipped: bool) -> bool {
        self.step_mut(id).is_some_and(|(_, step)| {
            step.skipped = skipped;
            true
        })
    }

    /// Replaces the items of select step `id`; false when `id` is not a select step.
    pub fn set_select_items(&mut self, id: &str, items: Vec<SelectItem>) -> bool {
        match self.step_mut(id) {
            Some((
                _,
                Step {
                    widget: Widget::Select(select),
                    ..
                },
            )) => {
                select.set_items(items);
                true
            }
            _ => false,
        }
    }

    /// Preselects the item `key` of select step `id`; false when unknown.
    pub fn set_select_default(&mut self, id: &str, key: &str) -> bool {
        match self.step_mut(id) {
            Some((
                _,
                Step {
                    widget: Widget::Select(select),
                    ..
                },
            )) => {
                select.set_default(key);
                true
            }
            _ => false,
        }
    }

    /// Replaces the text of text step `id`; false when `id` is not a text step.
    pub fn set_text(&mut self, id: &str, value: &str) -> bool {
        match self.step_mut(id) {
            Some((
                _,
                Step {
                    widget: Widget::Text(text),
                    ..
                },
            )) => {
                text.set_value(value);
                true
            }
            _ => false,
        }
    }

    /// Replaces the explanation under step `id`'s title.
    pub fn set_help(&mut self, id: &str, help: &str) -> bool {
        self.step_mut(id).is_some_and(|(_, step)| {
            help.clone_into(&mut step.help);
            true
        })
    }

    /// Replaces the final screen `id`, for text that depends on earlier work.
    pub fn set_done(&mut self, id: &str, done: Done) -> bool {
        match self.step_mut(id) {
            Some((
                _,
                Step {
                    widget: Widget::Done(widget),
                    ..
                },
            )) => {
                *widget = done;
                true
            }
            _ => false,
        }
    }

    /// Replaces the phases of progress step `id` with pending ones; false
    /// when `id` is not a progress step.
    pub fn set_phases(&mut self, id: &str, labels: &[&str]) -> bool {
        match self.step_mut(id) {
            Some((
                _,
                Step {
                    widget: Widget::Progress(progress),
                    ..
                },
            )) => {
                *progress = crate::Progress::new(labels);
                true
            }
            _ => false,
        }
    }

    /// Forgets the rows of list step `id`; the next entry loads them again.
    pub fn reset_list(&mut self, id: &str) -> bool {
        self.with_list(id, crate::SearchList::forget_rows)
    }

    /// Replaces all rows of list step `id` and marks it ready.
    pub fn set_rows(&mut self, id: &str, rows: Vec<SearchRow>) -> bool {
        self.with_list(id, |list| list.replace_rows(rows))
    }

    /// Adds rows to list step `id`; `more` keeps the "loading more" state.
    pub fn append_rows(&mut self, id: &str, rows: Vec<SearchRow>, more: bool) -> bool {
        self.with_list(id, |list| list.append_rows(rows, more))
    }

    /// Marks list step `id` as failed with a human message; F5 retries.
    pub fn set_load_failed(&mut self, id: &str, message: &str) -> bool {
        self.with_list(id, |list| {
            list.set_status(SearchStatus::Failed(message.to_owned()));
        })
    }

    fn with_list(&mut self, id: &str, apply: impl FnOnce(&mut crate::SearchList)) -> bool {
        match self.step_mut(id) {
            Some((
                _,
                Step {
                    widget: Widget::Search(list),
                    ..
                },
            )) => {
                apply(list);
                true
            }
            _ => false,
        }
    }

    /// Records the state of phase `phase` of progress step `id`. When every
    /// phase is done the wizard moves on and Back no longer returns here.
    /// False when `id` or `phase` does not exist.
    pub fn set_phase(&mut self, id: &str, phase: usize, state: PhaseState) -> bool {
        let current = self.current;
        let Some((index, step)) = self.step_mut(id) else {
            return false;
        };
        let Widget::Progress(progress) = &mut step.widget else {
            return false;
        };
        if !progress.set(phase, state) {
            return false;
        }
        if index == current && progress.all_done() {
            self.finish_progress(index);
        }
        true
    }

    /// Sends the user back to step `id` with `message` under its field and
    /// every input kept, for a failure only the server can detect. Steps after
    /// `id` stay in the history only if they came before it.
    pub fn reject(&mut self, id: &str, message: &str) -> bool {
        let Some((index, step)) = self.step_mut(id) else {
            return false;
        };
        step.error = Some(message.to_owned());
        self.history.retain(|visited| *visited < index);
        self.editing_from = None;
        self.current = index;
        self.mode = Mode::Normal;
        true
    }
}
