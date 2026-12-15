//! The session sidebar: one session list grouped by project (and by master when
//! more than one is registered), with quiet status, settings and devices below.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::IconSize;

use crate::theme::Type;

use crate::ui::Spacing;

use client_state::view::{MasterPhase, SessionStatus};
use iced::widget::{Space, column, container, row};
use iced::{Center, Color, Element, Fill, Length};

use crate::anim::reveal;
use crate::app::{App, Availability, CommandId, Message};
use crate::icons::{Icon, icon};
use crate::projects::{CatalogMsg, DialogMsg, Filter, groups};
use crate::theme::{self, Pal};
use crate::ui::{Action, ActionKind, ActionState, Ctx, Field, FieldState, SEMIBOLD, Tip, pad};

use heads::{master_head, project_head};

mod heads;
mod masters;
mod rows;

/// Focus target for session search.
pub(crate) const SEARCH_ID: &str = "sidebar-search";

/// The dot colour of a session status.
pub(crate) fn status_color(p: Pal, s: SessionStatus) -> Color {
    match s {
        SessionStatus::Running | SessionStatus::Queued => p.accent,
        SessionStatus::AwaitingApproval => p.amber,
        SessionStatus::Error => p.red,
        SessionStatus::Idle | SessionStatus::Unknown(_) => p.faint,
    }
}

/// The primary action: start a session.
fn new_session<'a>(app: &App, l: Ctx) -> Element<'a, Message> {
    let id = CommandId::NewSession;
    let state = match app.command(id).availability {
        Availability::Ready => ActionState::Enabled(id.press()),
        Availability::Disabled(reason) => {
            ActionState::Disabled(client_present::Wording::label(reason))
        }
    };
    Action::new("New session", ActionKind::Secondary, state)
        .icon(Icon::Plus)
        .width(Fill)
        .tall()
        .view(l)
}

/// Opens project management: add, rename, archive.
fn open_project<'a>(l: Ctx) -> Element<'a, Message> {
    Action::new(
        "Open project",
        ActionKind::Ghost,
        ActionState::Enabled(Message::Catalog(CatalogMsg::Dialog(DialogMsg::Open))),
    )
    .icon(Icon::Plus)
    .tip(Tip::new("Add or manage projects"))
    .width(Fill)
    .view(l)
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
    let mut list = column![].spacing(l.space(Spacing::Xxs));
    let ordinary_input = app.layers.inline().is_none();
    let gate = |element| crate::app::layers::gate(element, ordinary_input);
    list = list.push(gate(new_session(app, l)));
    list = list.push(Space::new().height(l.space(Spacing::Xs)));
    if let Some(notice) = masters::notice(app, l) {
        list = list.push(gate(notice));
    }
    if let [only] = app.model.masters.as_slice()
        && only.cached
        && !matches!(only.phase, MasterPhase::Ready)
    {
        let note = l.label("Offline · cached sessions", Type::Caption, p.faint);
        list = list.push(container(note).padding([l.space(Spacing::Xxs), l.space(Spacing::Md)]));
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
                .map(|s| rows::session(app, l, s, l.space(Spacing::Md), true));
            list = list.push(reveal(
                column(rows).spacing(l.space(Spacing::Xxs)),
                open,
                l.reduce,
            ));
        }
    }
    if !searching {
        list = list.push(gate(open_project(l)));
    }
    if searching && shown == 0 {
        let none = column![
            icon(Icon::Search, l.icon_size(IconSize::Lg), p.faint),
            l.label(format!("No sessions match “{query}”"), Type::Small, p.muted),
        ]
        .spacing(l.space(Spacing::Sm))
        .align_x(Center);
        list = list.push(
            container(none)
                .center_x(Fill)
                .padding([l.space(Spacing::Xl), l.space(Spacing::Md)]),
        );
    }
    if searching
        && app
            .catalog
            .results
            .as_ref()
            .is_none_or(|r| r.query != query)
    {
        let hint = l.label(
            "Enter searches every connected master",
            Type::Caption,
            p.faint,
        );
        list = list.push(container(hint).padding([l.space(Spacing::Sm), l.space(Spacing::Md)]));
    }
    if app.model.list.sessions.is_empty() && !searching {
        list = list.push(
            container(l.label("No sessions yet", Type::Small, p.faint))
                .padding([l.space(Spacing::Sm), l.space(Spacing::Md)]),
        );
    }
    crate::ui::Scroll::new(l, list).height(Fill).into()
}

/// The sidebar.
pub(crate) fn view<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    use crate::ui::TipPosition::{Bottom, Top};
    let p = l.pal;
    let header = row![
        container(icon(Icon::Sparkles, l.icon_size(IconSize::Sm), p.on_accent))
            .padding(l.space(Spacing::Sm))
            .style(theme::pill(p.accent, 7.0)),
        l.label("hn-code", Type::Prose, p.text).font(SEMIBOLD),
        Space::new().width(Fill),
        app.command_icon(crate::app::CommandId::ToggleSidebar, l, false, Bottom),
    ]
    .spacing(l.space(Spacing::Md))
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
    let archived = app.catalog.show_archived;
    let show = Action::icon_only(
        Icon::Eye,
        Tip::new(if archived {
            "Hide archived sessions"
        } else {
            "Show archived sessions"
        })
        .position(Top),
        ActionKind::Ghost,
        ActionState::Enabled(Message::Catalog(CatalogMsg::ShowArchived(!archived))),
    )
    .selected(archived)
    .view(l);
    let footer = row![
        Action::new(
            "Settings",
            ActionKind::Ghost,
            ActionState::Enabled(CommandId::Settings.press()),
        )
        .icon(Icon::Sliders)
        .width(Fill)
        .view(l),
        masters::entry(app, l),
        show,
        app.command_icon(CommandId::ToggleTheme, l, false, Top),
    ]
    .spacing(l.space(Spacing::Xxs))
    .align_y(Center);
    let ordinary_input = app.layers.inline().is_none();
    let gate = |element| crate::app::layers::gate(element, ordinary_input);
    container(column![
        gate(header.into()),
        Space::new().height(l.space(Spacing::Md)),
        gate(search.into()),
        Space::new().height(l.space(Spacing::Sm)),
        list(app, l),
        gate(
            container(footer)
                .padding(pad(
                    l.space(Spacing::Md),
                    l.space(Spacing::Xxs),
                    0.0,
                    l.space(Spacing::Xxs),
                ))
                .into()
        ),
    ])
    .padding(l.space(Spacing::Md))
    .width(Length::Fixed(app.settings.sidebar_width))
    .height(Fill)
    .style(theme::flat(p.sidebar))
    .into()
}
