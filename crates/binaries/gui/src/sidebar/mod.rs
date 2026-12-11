//! The session sidebar: recent sessions, then sessions grouped by project, and
//! by master when more than one is registered.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use client_state::view::{MasterPhase, SessionStatus};
use iced::widget::{Space, column, container, row};
use iced::{Center, Color, Element, Fill, Length};

use crate::anim::reveal;
use crate::app::{App, Availability, CommandId, Message};
use crate::icons::{Icon, icon};
use crate::projects::{CatalogMsg, Filter, groups};
use crate::theme::{self, Pal};
use crate::ui::{Action, ActionKind, ActionState, Ctx, Field, FieldState, SEMIBOLD, pad};

use heads::{master_head, project_head, projects_head, section};

mod heads;
mod masters;
mod rows;

/// Focus target for session search.
pub(crate) const SEARCH_ID: &str = "sidebar-search";

/// Sessions shown under RECENT.
const RECENT: usize = 3;

/// The dot colour of a session status.
pub(crate) fn status_color(p: Pal, s: SessionStatus) -> Color {
    match s {
        SessionStatus::Running | SessionStatus::Queued => p.accent,
        SessionStatus::AwaitingApproval => p.amber,
        SessionStatus::Error => p.red,
        SessionStatus::Idle | SessionStatus::Unknown(_) => p.faint,
    }
}

fn list<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    let p = l.pal;
    let query = app.search.trim();
    let searching = !query.is_empty();
    let filter = Filter {
        query,
        archived: app.catalog.show_archived,
    };
    let groups = groups(&app.model, filter, app.catalog.results_for(query));
    let mut list = column![].spacing(Spacing::Xs.pixels());
    let ordinary_input = app.layers.inline().is_none();
    let gate = |element| crate::app::layers::gate(element, ordinary_input);
    let recent: Vec<_> = app
        .model
        .list
        .sessions
        .iter()
        .filter(|session| !session.archived)
        .take(RECENT)
        .map(|session| session.id)
        .collect();
    let commands = [
        CommandId::Setup,
        CommandId::ProjectWizard,
        CommandId::SessionWizard,
        CommandId::ConnectDevice,
    ]
    .into_iter()
    .chain(app.active.map(CommandId::SessionSettings));
    for id in commands {
        let command = app.command(id);
        let state = match command.availability {
            Availability::Ready => ActionState::Enabled(id.press()),
            Availability::Disabled(reason) => {
                ActionState::Disabled(client_present::Wording::label(reason))
            }
        };
        list = list.push(gate(
            Action::new(command.title, ActionKind::Ghost, state).view(l),
        ));
    }
    if !searching {
        list = list.push(section(l, "RECENT"));
        let recent = app.model.list.sessions.iter().filter(|s| !s.archived);
        for s in recent.take(RECENT) {
            list = list.push(rows::session(app, l, s, 0.0, true));
        }
        list = list.push(Space::new().height(8));
    }
    list = list.push(gate(projects_head(app, l, searching)));
    if let [only] = app.model.masters.as_slice()
        && only.cached
        && !matches!(only.phase, MasterPhase::Ready)
    {
        let note = l.label("Offline · cached sessions", 11.5, p.faint);
        list = list.push(container(note).padding([Spacing::Xs.pixels(), Spacing::Md.pixels()]));
    }
    let mut shown = 0_usize;
    for group in &groups {
        if let Some(master) = group.master {
            list = list.push(gate(master_head(l, master)));
        }
        for proj in &group.projects {
            let open = !app.collapsed.contains(&proj.project.id) || searching;
            list = list.push(gate(project_head(app, l, proj, open)));
            shown = shown.saturating_add(proj.sessions.len());
            let rows = proj
                .sessions
                .iter()
                .map(|s| rows::session(app, l, s, 12.0, searching || !recent.contains(&s.id)));
            list = list.push(reveal(
                column(rows).spacing(Spacing::Xs.pixels()),
                open,
                l.reduce,
            ));
        }
    }
    if searching && shown == 0 {
        let none = column![
            icon(Icon::Search, 18.0, p.faint),
            l.label(format!("No sessions match “{query}”"), 12.5, p.muted),
        ]
        .spacing(Spacing::Sm.pixels())
        .align_x(Center);
        list = list.push(
            container(none)
                .center_x(Fill)
                .padding([Spacing::Xl.pixels(), Spacing::Md.pixels()]),
        );
    }
    if searching
        && app
            .catalog
            .results
            .as_ref()
            .is_none_or(|r| r.query != query)
    {
        let hint = l.label("Enter searches every connected master", 11.5, p.faint);
        list = list.push(container(hint).padding([Spacing::Sm.pixels(), Spacing::Md.pixels()]));
    }
    if app.model.list.sessions.is_empty() && !searching {
        list = list.push(
            container(l.label("No sessions yet", 12.0, p.faint))
                .padding([Spacing::Sm.pixels(), Spacing::Md.pixels()]),
        );
    }
    crate::ui::Scroll::new(l, list).height(Fill).into()
}

/// The sidebar.
pub(crate) fn view<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    use crate::ui::TipPosition::{Bottom, Top};
    let p = l.pal;
    let header = row![
        container(icon(Icon::Sparkles, 13.0, p.on_accent))
            .padding(Spacing::Sm.pixels())
            .style(theme::pill(p.accent, 7.0)),
        l.label("hn-code", 14.0, p.text).font(SEMIBOLD),
        Space::new().width(Fill),
        app.command_icon(crate::app::CommandId::ToggleSidebar, l, false, Bottom),
    ]
    .spacing(Spacing::Md.pixels())
    .align_y(Center);
    let search = Field::new(
        l,
        "Search sessions",
        "Search sessions",
        &app.search,
        FieldState::Editable(Box::new(Message::SearchChanged)),
    )
    .id(SEARCH_ID)
    .quiet()
    .on_submit(Message::Catalog(CatalogMsg::SearchSubmit));
    let footer = row![
        Space::new().width(Fill),
        app.command_icon(crate::app::CommandId::ToggleTheme, l, false, Top),
        app.command_icon(crate::app::CommandId::Settings, l, false, Top),
    ]
    .spacing(Spacing::Sm.pixels())
    .align_y(Center);
    let ordinary_input = app.layers.inline().is_none();
    let gate = |element| crate::app::layers::gate(element, ordinary_input);
    container(column![
        gate(header.into()),
        Space::new().height(12),
        gate(search.into()),
        Space::new().height(6),
        list(app, l),
        gate(masters::view(app, l)),
        gate(container(footer).padding(pad(10.0, 2.0, 0.0, 2.0)).into()),
    ])
    .padding(Spacing::Md.pixels())
    .width(Length::Fixed(app.settings.sidebar_width))
    .height(Fill)
    .style(theme::flat(p.sidebar))
    .into()
}
