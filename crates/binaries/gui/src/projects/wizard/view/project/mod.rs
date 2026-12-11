//! The folder, name and project pages.
use crate::prelude::*;

use crate::ui::Spacing;

use client_state::view::MasterPhase;
use iced::Element;
use iced::widget::column;

use crate::app::{App, Message};
use crate::ui::{Ctx, SEMIBOLD};
use crate::wizard::{choice_card, field};

use super::super::{Page, Wizard, WizardMsg};
use super::input;

pub(super) fn page<'a>(app: &'a App, l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    match w.page() {
        Page::Folder => folder(app, l, w),
        Page::Name => name(app, l, w),
        _ => pick(app, l, w),
    }
}

/// The master the project goes on, as cards when there is a choice.
fn masters<'a>(app: &'a App, l: Ctx, w: &'a Wizard) -> Option<Element<'a, Message>> {
    let ready: Vec<_> = app
        .model
        .masters
        .iter()
        .filter(|m| matches!(m.phase, MasterPhase::Ready))
        .collect();
    if ready.len() < 2 || w.project.is_some() {
        return None;
    }
    let mut cards = column![].spacing(Spacing::Sm.pixels());
    for master in ready {
        cards = cards.push(choice_card(
            l,
            master.label.as_str(),
            format!(
                "The repository is on {}.",
                crate::connection::master_place(&master.label)
            ),
            w.master == Some(master.id),
            super::m(WizardMsg::Master(master.id)),
        ));
    }
    Some(field(
        l,
        "Where is the repository?",
        None::<&str>,
        None,
        cards,
    ))
}

fn folder_field<'a>(app: &'a App, l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    let label = app.wizard_master_label(w.master);
    let check = if app.wizard_master_local(w.master) {
        "hn-code checks that it exists and is a Git repository."
    } else {
        "It is checked when the project is added."
    };
    let help = format!("The folder on {label} that holds your Git repository. {check}");
    let shown = w.flow.attempted() || !w.folder.trim().is_empty();
    let error = app.wizard_folder_issue(w).filter(|_| shown);
    field(
        l,
        "Repository folder",
        Some(help),
        error,
        input(l, "/home/you/my-project", &w.folder, WizardMsg::Folder),
    )
}

fn folder<'a>(app: &'a App, l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    let mut col = column![].spacing(Spacing::Lg.pixels());
    if let Some(master) = masters(app, l, w) {
        col = col.push(master);
    }
    col.push(adding(app, l, w, false)).into()
}

/// The project being added: its folder, or what was already added.
pub(super) fn adding<'a>(
    app: &'a App,
    l: Ctx,
    w: &'a Wizard,
    with_name: bool,
) -> Element<'a, Message> {
    let p = l.pal;
    if let Some(project) = w.registered {
        let name = app
            .model
            .list
            .projects
            .iter()
            .find(|p| p.id == project)
            .map_or_else(|| w.name_shown(), |p| p.name.clone());
        return column![
            l.label(format!("{name} is already added."), 14.0, p.text)
                .font(SEMIBOLD),
            l.label("Go on to finish the session.", 12.5, p.muted),
        ]
        .spacing(Spacing::Sm.pixels())
        .into();
    }
    let mut col = column![folder_field(app, l, w)].spacing(Spacing::Lg.pixels());
    if with_name {
        col = col.push(name_field(app, l, w));
    }
    col.into()
}

fn name_field<'a>(app: &'a App, l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    let shown = w.flow.attempted() || w.name.is_some();
    field(
        l,
        "Project name",
        Some("Shown in the sidebar. It starts as the folder's name."),
        app.wizard_name_issue(w).filter(|_| shown),
        input(l, "my-project", name_text(w), WizardMsg::Name),
    )
}

fn name_text(w: &Wizard) -> &str {
    w.name.as_deref().unwrap_or_default()
}

fn name<'a>(app: &'a App, l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    if w.registered.is_some() {
        return adding(app, l, w, false);
    }
    let derived = w.name_shown();
    let mut col = column![name_field(app, l, w)].spacing(Spacing::Lg.pixels());
    if w.name.is_none() {
        col = col.push(l.label(
            format!("Using \"{derived}\", the folder's name. Type to change it."),
            12.0,
            l.pal.muted,
        ));
    }
    col.push(field(
        l,
        "Default Git branch (optional)",
        Some("Leave it empty to use the repository’s current Git branch."),
        None,
        input(l, "main", &w.branch, WizardMsg::Branch),
    ))
    .into()
}

fn pick<'a>(app: &'a App, l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    let p = l.pal;
    let list = &app.model.list;
    if !list.loaded {
        return l.label("Reading your projects…", 13.0, p.amber).into();
    }
    let adds = app.wizard_adding(w);
    let projects: Vec<_> = list.projects.iter().filter(|p| !p.archived).collect();
    let mut col = column![].spacing(Spacing::Lg.pixels());
    if projects.is_empty() {
        col = col.push(l.label(
            "You have no projects yet. A project is a Git repository hn-code works in; add one to start.",
            13.0,
            p.muted,
        ));
    } else {
        let many = app.model.masters.len() > 1;
        let mut cards = column![].spacing(Spacing::Sm.pixels());
        for project in projects {
            let detail = if many {
                format!(
                    "{} on {}",
                    project.repo_path,
                    app.wizard_master_label(Some(project.id.master()))
                )
            } else {
                project.repo_path.clone()
            };
            cards = cards.push(choice_card(
                l,
                project.name.as_str(),
                detail,
                !adds && w.project == Some(project.id),
                super::m(WizardMsg::Project(project.id)),
            ));
        }
        cards = cards.push(choice_card(
            l,
            "Add another project",
            "Register a different repository folder.",
            adds,
            super::m(WizardMsg::AddProject),
        ));
        col = col.push(field(l, "Which project?", None::<&str>, None, cards));
    }
    if adds {
        if let Some(master) = masters(app, l, w) {
            col = col.push(master);
        }
        col = col.push(adding(app, l, w, true));
    }
    col.into()
}
