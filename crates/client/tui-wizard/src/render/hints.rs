//! Footer key hints.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::widget::Widget;
use crate::wizard::Mode;
use crate::{SearchStatus, Wizard};

/// The one-line key help for the wizard's current state.
pub(crate) fn hints(wizard: &Wizard) -> String {
    if wizard.mode == Mode::ConfirmCancel {
        return "y cancel   n keep going".to_owned();
    }
    let Some(step) = wizard.steps.get(wizard.current) else {
        return String::new();
    };
    let back = if wizard.history.is_empty() {
        "Esc cancel"
    } else {
        "Esc back"
    };
    let tail = format!("{back}   Ctrl-C cancel");
    match &step.widget {
        Widget::Select(_) => format!("\u{2191}/\u{2193} choose   Enter next   {tail}"),
        Widget::Text(_) | Widget::Secret(_) => format!("Enter next   {tail}"),
        Widget::Confirm(_) => format!("y/n   Enter next   {tail}"),
        Widget::Search(list) => match list.status() {
            SearchStatus::Failed(_) => format!("F5 try again   {tail}"),
            _ => {
                format!("type to filter   \u{2191}/\u{2193}   Enter select   {tail}")
            }
        },
        Widget::Review(_) => {
            format!("\u{2191}/\u{2193}   Enter edit or confirm   {tail}")
        }
        Widget::Progress(progress) => {
            if progress.failed().is_some() {
                format!("Enter try again   {tail}")
            } else if progress.any_running() {
                "Working\u{2026}   Ctrl-C cancel".to_owned()
            } else {
                tail
            }
        }
        Widget::Done(_) => "Enter finish".to_owned(),
    }
}
