//! The review page: every choice with an Edit link per section.
use crate::prelude::*;

use crate::ui::Spacing;

use iced::Element;
use iced::widget::column;

use crate::app::{App, Message};
use crate::projects::ProfileChoice;
use crate::ui::Ctx;
use crate::wizard::{Nav, review_section};

use super::super::{Page, Preset, Wait, Wizard, WizardMsg, describe};
use super::m;
use crate::labels::mode_name;

/// The edit button's message for the section of `page`.
fn edit(w: &Wizard, page: Page) -> Message {
    let index = w.kind.pages().iter().position(|p| *p == page).unwrap_or(0);
    m(WizardMsg::Nav(Nav::Edit(index)))
}

fn project_lines(app: &App, w: &Wizard) -> Vec<(&'static str, String)> {
    let name = w
        .inputs()
        .project
        .and_then(|id| app.model.list.projects.iter().find(|p| p.id == id))
        .map_or_else(|| "New project".into(), |p| p.name.clone());
    vec![("Project", name)]
}

fn wait_text(w: &Wizard) -> String {
    match w.inputs().wait {
        Wait::Keep => "The usual wait".into(),
        Wait::Never => "As long as it takes".into(),
        Wait::Seconds => format!("{} seconds", w.inputs().wait_text.trim()),
    }
}

fn permission_lines(w: &Wizard) -> Vec<(&'static str, String)> {
    let rules = w.rules_chosen();
    let allowed = match (w.inputs().preset, rules.is_empty()) {
        (Preset::Ask, _) | (_, true) => "Nothing; hn-code asks first".to_owned(),
        _ => rules.iter().map(describe).collect::<Vec<_>>().join("; "),
    };
    let mut lines = vec![("Without asking", allowed), ("Waits for you", wait_text(w))];
    if !w.inputs().remove.is_empty() {
        lines.push((
            "Removing",
            format!("{} existing rule(s)", w.inputs().remove.len()),
        ));
    }
    lines
}

fn model_text(app: &App, w: &Wizard) -> String {
    match app.wizard_profile(w) {
        Some(ProfileChoice::Profile(_, label)) => label,
        _ => "Keep the current model".into(),
    }
}

pub(super) fn review<'a>(app: &'a App, l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    let mut col = column![].spacing(l.space(Spacing::Md));

    col = col.push(review_section(
        l,
        "Project",
        &project_lines(app, w),
        edit(w, Page::Project),
    ));
    col = col.push(review_section(
        l,
        "Session",
        &[
            ("Model", model_text(app, w)),
            ("Mode", mode_name(w.inputs().mode).to_owned()),
            (
                "Title",
                if w.inputs().title.trim().is_empty() {
                    "Named after your first message".to_owned()
                } else {
                    w.inputs().title.trim().to_owned()
                },
            ),
        ],
        edit(w, Page::Model),
    ));
    col = col.push(review_section(
        l,
        "Permissions",
        &permission_lines(w),
        edit(w, Page::Permissions),
    ));
    col.into()
}
