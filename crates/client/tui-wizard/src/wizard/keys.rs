//! Key dispatch.
use crate::prelude::*;

use super::{Effect, Mode, Outcome, Wizard};
use crate::widget::{Flow, Widget};

impl Wizard {
    pub(super) fn on_key(&mut self, key: Key) {
        if self.mode == Mode::ConfirmCancel {
            self.mode = match key {
                Key::Char('y' | 'Y') | Key::Enter | Key::Ctrl('c') => {
                    self.outcome = Some(Outcome::Cancelled);
                    Mode::ConfirmCancel
                }
                _ => Mode::Normal,
            };
            return;
        }
        match key {
            Key::Ctrl('c') => self.mode = Mode::ConfirmCancel,
            Key::Esc => self.back(),
            key => self.on_widget_key(key),
        }
    }

    fn on_widget_key(&mut self, key: Key) {
        let rows: Vec<usize> = self.review_rows().iter().map(|row| row.step).collect();
        let sections = rows.len();
        let current = self.current;
        let Some(step) = self.steps.get_mut(current) else {
            return;
        };
        let id = step.id.clone();
        let flow = match &mut step.widget {
            Widget::Review(review) => {
                review.key(key, sections);
                let target = rows.get(review.cursor()).copied();
                if let (Key::Enter | Key::Char('e'), Some(target)) = (key, target) {
                    self.edit(target);
                    return;
                }
                if key == Key::Enter {
                    Flow::Submit
                } else {
                    Flow::Stay
                }
            }
            Widget::Progress(progress) => {
                if matches!(key, Key::Enter | Key::Char('r'))
                    && let Some(failed) = progress.failed()
                {
                    progress.reset_open();
                    self.effects.push(Effect::Run {
                        step: id.clone(),
                        from: failed,
                    });
                }
                Flow::Stay
            }
            Widget::Done(_) => {
                if key == Key::Enter {
                    self.outcome = Some(Outcome::Completed);
                }
                Flow::Stay
            }
            widget => {
                step.error = None;
                widget.key(key)
            }
        };
        match flow {
            Flow::Submit => self.submit(),
            Flow::Reload => {
                if let Some(Widget::Search(list)) =
                    self.steps.get_mut(current).map(|step| &mut step.widget)
                {
                    list.reset_for_reload();
                }
                self.effects.push(Effect::Load(id));
            }
            Flow::Stay => {}
        }
    }
}
