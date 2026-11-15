//! The session sidebar: recent sessions and sessions grouped by project.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{SessionRow, SessionStatus};
use iced::widget::{Space, button, column, container, row, scrollable, text, text_input};
use iced::{Center, Color, Element, Fill, Length};

use crate::anim::{chevron, reveal};
use crate::app::{App, Message};
use crate::icons::{Icon, icon};
use crate::settings::SettingsMsg;
use crate::theme::{self, Pal};
use crate::ui::{Look, MEDIUM, SEMIBOLD, pad};

mod masters;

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

fn session_row<'a>(app: &'a App, l: Look, s: &'a SessionRow, indent: f32) -> Element<'a, Message> {
    let p = l.pal;
    let selected = app.active == Some(s.id);
    let name = if s.title.is_empty() {
        "Untitled session"
    } else {
        s.title.as_str()
    };
    let mut title = l.label(name, 13.0, if selected { p.text } else { p.muted });
    if selected {
        title = title.font(MEDIUM);
    }
    let running = matches!(s.status, SessionStatus::Running);
    let dot = l.status_dot(status_color(p, s.status), 6.0, running);
    let mut line = row![
        Space::new().width(indent),
        container(dot).width(12).center_x(12),
        container(title.wrapping(text::Wrapping::None))
            .width(Fill)
            .clip(true),
    ]
    .spacing(6)
    .align_y(Center);
    if s.pending_approvals > 0 {
        line = line.push(l.label(s.pending_approvals.to_string(), 11.0, p.amber));
    }
    let b = button(line)
        .width(Fill)
        .padding([5, 10])
        .style(theme::nav(p, selected))
        .on_press(Message::SelectSession(s.id));
    let base = if selected {
        p.active
    } else {
        Color::TRANSPARENT
    };
    l.fx(
        b,
        base,
        if selected { p.active } else { p.hover },
        theme::R_MD,
    )
}

fn list<'a>(app: &'a App, l: Look) -> Element<'a, Message> {
    let p = l.pal;
    let query = app.search.trim().to_lowercase();
    let matches = |s: &SessionRow| query.is_empty() || s.title.to_lowercase().contains(&query);
    let mut list = column![].spacing(1);
    if query.is_empty() {
        list = list.push(section(l, "RECENT"));
        for s in app.model.list.sessions.iter().take(RECENT) {
            list = list.push(session_row(app, l, s, 0.0));
        }
    }
    list = list.push(Space::new().height(8));
    list = list.push(section(
        l,
        if query.is_empty() {
            "PROJECTS"
        } else {
            "RESULTS"
        },
    ));
    for proj in &app.model.list.projects {
        let rows: Vec<&SessionRow> = app
            .model
            .sessions_in(proj.id)
            .filter(|s| matches(s))
            .collect();
        if rows.is_empty() && !query.is_empty() {
            continue;
        }
        let open = !app.collapsed.contains(&proj.id) || !query.is_empty();
        let head = button(
            row![
                chevron(13.0, p.faint, open, l.reduce),
                icon(Icon::Folder, 14.0, p.muted),
                l.label(proj.name.as_str(), 13.0, p.text).font(MEDIUM),
                Space::new().width(Fill),
                l.label(rows.len().to_string(), 11.0, p.faint),
            ]
            .spacing(7)
            .align_y(Center),
        )
        .width(Fill)
        .padding([5, 10])
        .style(theme::nav(p, false))
        .on_press(Message::ToggleProject(proj.id));
        list = list.push(l.fx(head, Color::TRANSPARENT, p.hover, theme::R_MD));
        let rows = column(rows.into_iter().map(|s| session_row(app, l, s, 12.0))).spacing(1);
        list = list.push(reveal(rows, open, l.reduce));
    }
    if !query.is_empty() && !app.model.list.sessions.iter().any(matches) {
        let none = column![
            icon(Icon::Search, 18.0, p.faint),
            l.label(
                format!("No sessions match “{}”", app.search.trim()),
                12.5,
                p.muted
            ),
        ]
        .spacing(6)
        .align_x(Center);
        list = list.push(container(none).center_x(Fill).padding([28, 8]));
    }
    if app.model.list.sessions.is_empty() && query.is_empty() {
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
