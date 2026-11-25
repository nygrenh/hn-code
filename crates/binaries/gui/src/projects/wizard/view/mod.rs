//! A guided choice, review and confirmation overlay.
use crate::prelude::*;

use super::{Kind, Step, WizardMsg};
use crate::app::{App, Message};
use crate::projects::{CatalogMsg, MasterChoice, ProfileChoice};
use crate::theme;
use crate::ui::Look;
use client_state::view::{MasterPhase, Mode};
use iced::widget::{button, column, container, pick_list, row, scrollable, text_input};
use iced::{Element, Fill};

fn msg(m: WizardMsg) -> Message {
    Message::Catalog(CatalogMsg::Wizard(m))
}
fn action<'a>(l: Look, label: &'a str, event: Option<WizardMsg>) -> Element<'a, Message> {
    button(l.label(label, 13.0, l.pal.text))
        .padding([7, 12])
        .style(theme::ghost(l.pal, false, theme::R_SM))
        .on_press_maybe(event.map(msg))
        .into()
}

pub(crate) fn view<'a>(app: &'a App, l: Look) -> Option<Element<'a, Message>> {
    let w = app.catalog.wizard.as_ref()?;
    let p = l.pal;
    let busy = w.pending.is_some();
    let title = match w.kind {
        Kind::Project => "Project and first session",
        Kind::Session => "New session",
        Kind::Settings(_) => "Session settings",
    };
    let mut body = column![
        l.label(title, 20.0, p.text),
        l.label(
            match w.step {
                Step::Project => "1 · Choose a project",
                Step::Options => "2 · Model and mode",
                Step::Review => "3 · Review and confirm",
            },
            13.0,
            p.muted
        )
    ]
    .spacing(14);
    if let Kind::Settings(session) = w.kind
        && let Some(row) = app.model.row(session)
    {
        body = body.push(l.label(format!("Session: {}", row.title), 14.0, p.text));
    }
    if w.step == Step::Project {
        if w.kind == Kind::Project && w.project.is_none() {
            let choices: Vec<_> = app
                .model
                .masters
                .iter()
                .filter(|m| matches!(m.phase, MasterPhase::Ready))
                .map(|m| MasterChoice(m.id, m.label.clone()))
                .collect();
            let selected = choices.iter().find(|c| Some(c.0) == w.master).cloned();
            body = body.push(
                pick_list(choices, selected, |c| msg(WizardMsg::Master(c)))
                    .placeholder("Connected master"),
            );
            body = body.push(l.label("Use a repository path on the selected master's machine. Registration keeps your repository in place.", 13.0, p.muted));
            body = body.push(
                text_input("Project name", &w.name)
                    .on_input(|s| msg(WizardMsg::Name(s)))
                    .padding(8),
            );
            body = body.push(
                text_input("Repository path on master", &w.path)
                    .on_input(|s| msg(WizardMsg::Path(s)))
                    .padding(8),
            );
            body = body.push(
                text_input("Default branch (blank detects it)", &w.branch)
                    .on_input(|s| msg(WizardMsg::Branch(s)))
                    .padding(8),
            );
        } else {
            for project in app.model.list.projects.iter().filter(|p| !p.archived) {
                let master = app
                    .model
                    .masters
                    .iter()
                    .find(|m| m.id == project.id.master());
                let label = format!(
                    "{} · {}{}",
                    project.name,
                    master.map_or("Unknown master", |m| m.label.as_str()),
                    if w.project == Some(project.id) {
                        " · selected"
                    } else {
                        ""
                    }
                );
                body = body.push(
                    button(l.label(label, 13.0, p.text))
                        .on_press(msg(WizardMsg::Project(project.id))),
                );
            }
            if app.model.list.projects.is_empty() {
                body = body.push(l.label(
                    "No projects yet. Close this wizard and choose Project and first session.",
                    13.0,
                    p.amber,
                ));
            }
            if w.kind == Kind::Project {
                body = body.push(l.label("Your project is already registered. Continue with its first session or close and create a session later.", 13.0, p.amber));
            }
        }
    } else if w.step == Step::Options {
        let offers = w.master.and_then(|m| app.catalog.offers.get(&m));
        let profiles: Vec<_> = offers
            .into_iter()
            .flat_map(|o| &o.profiles)
            .map(|p| ProfileChoice::Profile(*p.id.id(), format!("{} · {}", p.name, p.model)))
            .collect();
        if profiles.is_empty() {
            body = body.push(l.label("Add a model profile on this master before creating a session. Close this wizard and open Model profiles, then return here.", 13.0, p.amber));
        }
        body = body.push(
            pick_list(profiles, w.profile.clone(), |v| msg(WizardMsg::Profile(v)))
                .placeholder("Choose model by name"),
        );
        for (mode, label) in [
            (
                Mode::Ask,
                "Ask · Answer questions using read-only tools; no changes",
            ),
            (Mode::Plan, "Plan · Explore and propose a plan; no changes"),
            (Mode::Agent, "Agent · Make changes with tool approvals"),
        ] {
            let available = offers.is_some_and(|o| o.modes.contains(&mode));
            body = body.push(
                button(l.label(label, 13.0, if w.mode == mode { p.accent } else { p.text }))
                    .on_press_maybe(available.then(|| msg(WizardMsg::Mode(mode)))),
            );
        }
        if matches!(w.kind, Kind::Settings(_)) {
            body = body.push(l.label("Approval timeout: blank keeps current, unlimited waits indefinitely, or enter seconds (30–86400). Existing tool allow rules and composer overrides are retained.", 13.0, p.muted));
            body = body.push(
                text_input("Keep current timeout", &w.timeout)
                    .on_input(|s| msg(WizardMsg::Timeout(s)))
                    .padding(8),
            );
        }
    } else {
        let master = app
            .model
            .masters
            .iter()
            .find(|m| Some(m.id) == w.master)
            .map_or("Unknown master", |m| m.label.as_str());
        let project = w
            .project
            .and_then(|id| app.model.list.projects.iter().find(|p| p.id == id))
            .map_or(w.name.as_str(), |p| p.name.as_str());
        body = body.push(l.label(
            format!(
                "Master: {master}\nProject: {project}\nModel: {}\nMode: {}",
                w.profile.as_ref().map_or_else(
                    || if matches!(w.kind, Kind::Settings(_)) {
                        "Keep current model".into()
                    } else {
                        "Choose model".into()
                    },
                    ToString::to_string
                ),
                w.mode
            ),
            14.0,
            p.text,
        ));
        if w.kind == Kind::Project && w.project.is_none() {
            body = body.push(l.label(
                format!(
                    "Repository: {}\nBranch: {}",
                    w.path,
                    if w.branch.trim().is_empty() {
                        "detect default"
                    } else {
                        &w.branch
                    }
                ),
                13.0,
                p.muted,
            ));
        }
        if matches!(w.kind, Kind::Settings(_)) {
            body = body.push(l.label(format!("Approval timeout: {}\nChanges are queued in session order. Allow rules and composer overrides are retained.", if w.timeout.trim().is_empty() { "keep current" } else { &w.timeout }), 13.0, p.muted));
        } else {
            body = body.push(l.label("Confirm creates the session and opens its conversation. If session creation fails, a registered project remains available for retry.", 13.0, p.muted));
        }
    }
    if let Some(note) = &w.note {
        body = body.push(l.label(note.as_str(), 13.0, p.amber));
    }
    let confirm = if matches!(w.kind, Kind::Settings(_)) {
        "Queue settings"
    } else if w.project.is_some() {
        "Create session"
    } else {
        "Register project and create session"
    };
    let mut buttons = row![action(l, "Cancel", (!busy).then_some(WizardMsg::Close))].spacing(8);
    if w.step != Step::Project {
        buttons = buttons.push(action(l, "Back", (!busy).then_some(WizardMsg::Back)));
    }
    buttons = buttons.push(if w.step == Step::Review {
        action(
            l,
            confirm,
            (!busy && !w.uncertain).then_some(WizardMsg::Confirm),
        )
    } else {
        action(l, "Next", (!busy).then_some(WizardMsg::Next))
    });
    body = body.push(buttons);
    let panel = container(scrollable(body))
        .padding(24)
        .max_width(620)
        .max_height(720)
        .style(theme::bordered(p, p.surface, theme::R_MD));
    Some(
        iced::widget::mouse_area(
            container(panel)
                .center(Fill)
                .padding(16)
                .style(theme::flat(iced::Color::from_rgba(0.0, 0.0, 0.0, 0.5))),
        )
        .on_press(Message::Noop)
        .into(),
    )
}
