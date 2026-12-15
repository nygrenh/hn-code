//! The folder, name and project pages.
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use client_state::view::MasterPhase;
use iced::Element;
use iced::widget::column;

use crate::app::{App, Message};
use crate::ui::Ctx;
use crate::wizard::{choice_card, field};

use super::super::check::Field;
use super::super::{Wizard, WizardMsg};
use super::input;

/// The master the project goes on, as cards when there is a choice.
fn masters<'a>(app: &'a App, l: Ctx, w: &'a Wizard) -> Option<Element<'a, Message>> {
    let ready: Vec<_> = app
        .model
        .masters
        .iter()
        .filter(|m| matches!(m.phase, MasterPhase::Ready))
        .collect();
    if ready.len() < 2 || w.inputs().project.is_some() {
        return None;
    }
    let mut cards = column![].spacing(l.space(Spacing::Sm));
    for master in ready {
        cards = cards.push(choice_card(
            l,
            master.label.as_str(),
            format!(
                "The repository is on {}.",
                crate::connection::master_place(&master.label)
            ),
            w.inputs().master == Some(master.id),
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
    let label = app.wizard_master_label(w.inputs().master);
    let check = if app.wizard_master_local(w.inputs().master) {
        "hn-code checks that it exists and is a Git repository."
    } else {
        "It is checked when the project is added."
    };
    let help = format!("The folder on {label} that holds your Git repository. {check}");
    let shown = w.flow.attempted() || !w.inputs().folder.trim().is_empty();
    let error = app.wizard_folder_issue(w).filter(|_| shown);
    field(
        l,
        "Repository folder",
        Some(help),
        error,
        input(
            l,
            Some(Field::Folder),
            "/home/you/my-project",
            &w.inputs().folder,
            WizardMsg::Folder,
        ),
    )
}

fn name_field<'a>(app: &'a App, l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    let shown = w.flow.attempted() || w.inputs().name.is_some();
    field(
        l,
        "Project name",
        Some("Shown in the sidebar. It starts as the folder's name."),
        app.wizard_name_issue(w).filter(|_| shown),
        input(
            l,
            Some(Field::Name),
            "my-project",
            name_text(w),
            WizardMsg::Name,
        ),
    )
}

fn name_text(w: &Wizard) -> &str {
    w.inputs().name.as_deref().unwrap_or_default()
}

pub(super) fn form<'a>(app: &'a App, l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    let mut col = column![].spacing(l.space(Spacing::Lg));
    if let Some(master) = masters(app, l, w) {
        col = col.push(master);
    }
    col.push(folder_field(app, l, w))
        .push(name_field(app, l, w))
        .push(field(
            l,
            "Default Git branch (optional)",
            Some("Leave it empty to use the repository’s current Git branch."),
            w.field_issue(Field::Branch),
            input(
                l,
                Some(Field::Branch),
                "main",
                &w.inputs().branch,
                WizardMsg::Branch,
            ),
        ))
        .into()
}

pub(super) fn pick<'a>(app: &'a App, l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    let p = l.pal;
    let list = &app.model.list;
    if !list.loaded {
        return l
            .label("Reading your projects…", Type::Body, p.amber)
            .into();
    }
    let projects: Vec<_> = list.projects.iter().filter(|p| !p.archived).collect();
    let mut col = column![].spacing(l.space(Spacing::Lg));
    if projects.is_empty() {
        col = col.push(l.label(
            "You have no projects yet. A project is a Git repository hn-code works in; add one to start.",
            Type::Body,
            p.muted,
        ));
    } else {
        let many = app.model.masters.len() > 1;
        let mut cards = column![].spacing(l.space(Spacing::Sm));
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
                w.inputs().project == Some(project.id),
                super::m(WizardMsg::Project(project.id)),
            ));
        }
        col = col.push(field(l, "Which project?", None::<&str>, None, cards));
    }
    col.push(crate::wizard::outline(
        l,
        "Add project",
        super::m(WizardMsg::AddProject),
    ))
    .into()
}
