//! The session sidebar: recent sessions, then sessions grouped by project, and
//! by master when more than one is registered.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{MasterPhase, SessionStatus};
use iced::widget::{Space, button, column, container, row, scrollable, text_input};
use iced::{Center, Color, Element, Fill, Length};

use crate::anim::{chevron, reveal};
use crate::app::{App, Message};
use crate::icons::{Icon, icon};
use crate::model::MasterRow;
use crate::projects::{CatalogMsg, DialogMsg, Filter, ProjectGroup, groups};
use crate::settings::SettingsMsg;
use crate::theme::{self, Pal};
use crate::ui::{Look, MEDIUM, SEMIBOLD, pad};

mod masters;
mod rows;

/// Sessions shown under RECENT.
const RECENT: usize = 3;

/// The dot colour of a session status.
pub(crate) fn status_color(p: Pal, s: SessionStatus) -> Color {
    match s {
        SessionStatus::Running | SessionStatus::Queued => p.accent,
        SessionStatus::AwaitingApproval => p.amber,
        SessionStatus::Error => p.red,
        _ => p.faint,
    }
}

fn section<'a>(l: Look, name: &'a str) -> Element<'a, Message> {
    container(l.label(name, 11.0, l.pal.faint).font(SEMIBOLD))
        .padding([6, 10])
        .into()
}

fn project_head<'a>(
    app: &'a App,
    l: Look,
    group: &ProjectGroup<'a>,
    open: bool,
) -> Element<'a, Message> {
    let p = l.pal;
    let proj = group.project;
    let mut head = row![
        chevron(13.0, p.faint, open, l.reduce),
        icon(Icon::Folder, 14.0, p.muted),
        l.label(proj.name.as_str(), 13.0, p.text).font(MEDIUM),
    ]
    .spacing(7)
    .align_y(Center);
    if proj.archived {
        head = head.push(l.label("archived", 10.5, p.faint));
    }
    head = head.push(Space::new().width(Fill)).push(l.label(
        group.sessions.len().to_string(),
        11.0,
        p.faint,
    ));
    let toggle = button(head)
        .width(Fill)
        .padding([5, 4])
        .style(theme::nav(p, false))
        .on_press(Message::ToggleProject(proj.id));
    let mut line = row![l.fx(toggle, Color::TRANSPARENT, p.hover, theme::R_MD)]
        .spacing(2)
        .align_y(Center);
    if app.sink.is_some() && !proj.archived {
        let add = l.icon_btn(
            Icon::Plus,
            12.0,
            false,
            Message::Catalog(CatalogMsg::NewSession(proj.id)),
        );
        line = line.push(l.tip(
            add,
            "New session",
            None,
            iced::widget::tooltip::Position::Right,
        ));
    }
    line.into()
}

fn master_head<'a>(l: Look, m: &'a MasterRow) -> Element<'a, Message> {
    let p = l.pal;
    let (color, pulse) = masters::phase_tone(p, m.phase);
    row![
        container(l.status_dot(color, 6.0, pulse))
            .width(12)
            .center_x(12),
        l.label(m.label.as_str(), 12.0, p.muted).font(SEMIBOLD),
        Space::new().width(Fill),
        l.label(m.status(), 10.5, p.faint),
    ]
    .spacing(6)
    .align_y(Center)
    .padding(pad(8.0, 10.0, 2.0, 4.0))
    .into()
}

fn projects_head<'a>(app: &'a App, l: Look, searching: bool) -> Element<'a, Message> {
    use iced::widget::tooltip::Position::Bottom;
    let archived = app.catalog.show_archived;
    let show = l.icon_btn(
        Icon::Eye,
        12.0,
        archived,
        Message::Catalog(CatalogMsg::ShowArchived(!archived)),
    );
    let manage = l.icon_btn(
        Icon::Plus,
        12.0,
        false,
        Message::Catalog(CatalogMsg::Dialog(DialogMsg::Open)),
    );
    let tip = if archived {
        "Hide archived"
    } else {
        "Show archived"
    };
    row![
        section(l, if searching { "RESULTS" } else { "PROJECTS" }),
        Space::new().width(Fill),
        l.tip(show, tip, None, Bottom),
        l.tip(manage, "Manage projects", None, Bottom),
    ]
    .spacing(2)
    .align_y(Center)
    .into()
}

fn list<'a>(app: &'a App, l: Look) -> Element<'a, Message> {
    let p = l.pal;
    let query = app.search.trim();
    let searching = !query.is_empty();
    let filter = Filter {
        query,
        archived: app.catalog.show_archived,
    };
    let groups = groups(&app.model, filter, app.catalog.results_for(query));
    let mut list = column![].spacing(1);
    if !searching {
        list = list.push(section(l, "RECENT"));
        let recent = app.model.list.sessions.iter().filter(|s| !s.archived);
        for s in recent.take(RECENT) {
            list = list.push(rows::session(app, l, s, 0.0));
        }
        list = list.push(Space::new().height(8));
    }
    list = list.push(projects_head(app, l, searching));
    if let [only] = app.model.masters.as_slice()
        && only.cached
        && !matches!(only.phase, MasterPhase::Ready)
    {
        let note = l.label("Offline · cached sessions", 11.5, p.faint);
        list = list.push(container(note).padding([2, 10]));
    }
    let mut shown = 0_usize;
    for group in &groups {
        if let Some(master) = group.master {
            list = list.push(master_head(l, master));
        }
        for proj in &group.projects {
            let open = !app.collapsed.contains(&proj.project.id) || searching;
            list = list.push(project_head(app, l, proj, open));
            shown = shown.saturating_add(proj.sessions.len());
            let rows = proj.sessions.iter().map(|s| rows::session(app, l, s, 12.0));
            list = list.push(reveal(column(rows).spacing(1), open, l.reduce));
        }
    }
    if searching && shown == 0 {
        let none = column![
            icon(Icon::Search, 18.0, p.faint),
            l.label(format!("No sessions match “{query}”"), 12.5, p.muted),
        ]
        .spacing(6)
        .align_x(Center);
        list = list.push(container(none).center_x(Fill).padding([28, 8]));
    }
    if searching
        && app
            .catalog
            .results
            .as_ref()
            .is_none_or(|r| r.query != query)
    {
        let hint = l.label("Enter searches every connected master", 11.5, p.faint);
        list = list.push(container(hint).padding([6, 10]));
    }
    if app.model.list.sessions.is_empty() && !searching {
        list = list.push(container(l.label("No sessions yet", 12.0, p.faint)).padding([6, 10]));
    }
    let bar = scrollable::Scrollbar::new()
        .width(5)
        .scroller_width(5)
        .margin(1);
    scrollable(list)
        .style(theme::scrollbar(p))
        .height(Fill)
        .direction(scrollable::Direction::Vertical(bar))
        .into()
}

/// The sidebar.
pub(crate) fn view<'a>(app: &'a App, l: Look) -> Element<'a, Message> {
    use iced::widget::tooltip::Position::{Bottom, Top};
    let p = l.pal;
    let header = row![
        container(icon(Icon::Sparkles, 13.0, p.on_accent))
            .padding(5)
            .style(theme::pill(p.accent, 7.0)),
        l.label("Tau", 14.0, p.text).font(SEMIBOLD),
        Space::new().width(Fill),
        l.tip(
            l.icon_btn(Icon::Sidebar, 16.0, false, Message::ToggleSidebar),
            "Hide sidebar",
            Some("Ctrl B"),
            Bottom
        ),
    ]
    .spacing(8)
    .align_y(Center);
    let search = text_input("Search sessions", &app.search)
        .on_input(Message::SearchChanged)
        .on_submit(Message::Catalog(CatalogMsg::SearchSubmit))
        .size(l.ui(13.0))
        .padding([6, 10])
        .style(theme::field(p));
    let theme_icon = if p.dark { Icon::Sun } else { Icon::Moon };
    let footer = row![
        Space::new().width(Fill),
        l.tip(
            l.icon_btn(theme_icon, 15.0, false, Message::ToggleTheme),
            "Toggle theme",
            Some("Ctrl T"),
            Top
        ),
        l.tip(
            l.icon_btn(
                Icon::Sliders,
                15.0,
                false,
                Message::Settings(SettingsMsg::Toggle)
            ),
            "Settings",
            Some("Ctrl ,"),
            Top
        ),
    ]
    .spacing(6)
    .align_y(Center);
    container(column![
        header,
        Space::new().height(12),
        search,
        Space::new().height(6),
        list(app, l),
        masters::view(app, l),
        container(footer).padding(pad(10.0, 2.0, 0.0, 2.0)),
    ])
    .padding(12)
    .width(Length::Fixed(app.settings.sidebar_width))
    .height(Fill)
    .style(theme::flat(p.sidebar))
    .into()
}
