//! The review page: every choice with an Edit link per section.
use crate::prelude::*;

use crate::ui::Spacing;

use iced::Element;
use iced::widget::column;

use crate::app::{App, Message};
use crate::projects::ProfileChoice;
use crate::ui::Ctx;
use crate::wizard::{Nav, review_section};

use super::super::{Kind, Page, Preset, Wait, Wizard, WizardMsg, describe};
use super::m;
use crate::labels::mode_name;

/// The edit button's message for the section of `page`.
fn edit(w: &Wizard, page: Page) -> Message {
    let index = w.kind.pages().iter().position(|p| *p == page).unwrap_or(0);
    m(WizardMsg::Nav(Nav::Edit(index)))
}

fn project_lines(app: &App, w: &Wizard) -> Vec<(&'static str, String)> {
    if app.wizard_adding(w) {
        let mut lines = vec![
            ("Folder", w.folder.trim().to_owned()),
            ("Name", w.name_shown().trim().to_owned()),
        ];
        if !w.branch.trim().is_empty() {
            lines.push(("Git branch", w.branch.trim().to_owned()));
        }
        return lines;
    }
    let name = w
        .project
        .and_then(|id| app.model.list.projects.iter().find(|p| p.id == id))
        .map_or_else(String::new, |p| p.name.clone());
    vec![("Project", name)]
}

fn wait_text(w: &Wizard) -> String {
    match w.wait {
        Wait::Keep => "The usual wait".into(),
        Wait::Never => "As long as it takes".into(),
        Wait::Seconds => format!("{} seconds", w.wait_text.trim()),
    }
}

fn permission_lines(w: &Wizard) -> Vec<(&'static str, String)> {
    let rules = w.rules_chosen();
    let allowed = match (w.preset, rules.is_empty()) {
        (Preset::Ask, _) | (_, true) => "Nothing; hn-code asks first".to_owned(),
        _ => rules.iter().map(describe).collect::<Vec<_>>().join("; "),
    };
    let mut lines = vec![("Without asking", allowed), ("Waits for you", wait_text(w))];
    if !w.remove.is_empty() {
        lines.push(("Removing", format!("{} existing rule(s)", w.remove.len())));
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
    let mut col = column![].spacing(Spacing::Md.pixels());
    match w.kind {
        Kind::Project => {
            col = col.push(review_section(
                l,
                "Project",
                &project_lines(app, w),
                edit(w, Page::Folder),
            ));
        }
        Kind::Session => {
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
                    ("Mode", mode_name(w.mode).to_owned()),
                    (
                        "Title",
                        if w.title.trim().is_empty() {
                            "Named after your first message".to_owned()
                        } else {
                            w.title.trim().to_owned()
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
        }
        Kind::Settings(_) => {
            col = col.push(review_section(
                l,
                "Changes",
                &[
                    ("Model", model_text(app, w)),
                    ("Mode", mode_name(w.mode).to_owned()),
                ],
                edit(w, Page::Model),
            ));
            col = col.push(review_section(
                l,
                "Permissions",
                &permission_lines(w),
                edit(w, Page::Permissions),
            ));
        }
    }
    col.into()
}
