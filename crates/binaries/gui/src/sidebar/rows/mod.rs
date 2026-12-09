//! One session row with its action menu, inline rename and delete confirmation.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{SessionRow, SessionStatus};
use iced::widget::{Space, button, column, container, row, text, text_input};
use iced::{Center, Color, Element, Fill};

use crate::app::{App, Message};
use crate::icons::Icon;
use crate::projects::CatalogMsg;
use crate::theme;
use crate::ui::{Look, MEDIUM, pad};

use super::status_color;

fn cat(m: CatalogMsg) -> Message {
    Message::Catalog(m)
}

/// A small text action.
fn action<'a>(l: Look, label: &'a str, color: Color, m: Message) -> Element<'a, Message> {
    let p = l.pal;
    let b = button(l.label(label, 12.0, color))
        .padding([3, 8])
        .style(theme::ghost(p, false, theme::R_SM))
        .on_press(m);
    l.fx(b, Color::TRANSPARENT, p.hover, theme::R_SM)
}

fn rename<'a>(l: Look, value: &'a str, indent: f32) -> Element<'a, Message> {
    let p = l.pal;
    let field = text_input("Session title", value)
        .id(crate::projects::RENAME_ID)
        .on_input(|s| cat(CatalogMsg::RenameInput(s)))
        .on_submit(cat(CatalogMsg::RenameSubmit))
        .size(l.ui(13.0))
        .padding([4, 8])
        .style(theme::field(p));
    row![
        Space::new().width(indent),
        field,
        l.icon_btn(Icon::Check, 13.0, false, cat(CatalogMsg::RenameSubmit)),
        l.icon_btn(Icon::X, 13.0, false, cat(CatalogMsg::RenameCancel)),
    ]
    .spacing(4)
    .align_y(Center)
    .padding([2, 6])
    .into()
}

fn menu<'a>(l: Look, s: &'a SessionRow, indent: f32) -> Element<'a, Message> {
    let p = l.pal;
    let archive = if s.archived {
        action(l, "Unarchive", p.muted, cat(CatalogMsg::Unarchive(s.id)))
    } else {
        action(l, "Archive", p.muted, cat(CatalogMsg::Archive(s.id)))
    };
    row![
        Space::new().width(indent + 18.0),
        action(l, "Rename", p.muted, cat(CatalogMsg::StartRename(s.id))),
        archive,
        action(l, "Delete…", p.red, cat(CatalogMsg::Delete(s.id))),
    ]
    .spacing(2)
    .align_y(Center)
    .into()
}

fn confirm<'a>(l: Look, name: &str, indent: f32) -> Element<'a, Message> {
    let p = l.pal;
    let ask = l
        .label(
            format!("Delete “{name}” with its worktree and history?"),
            12.0,
            p.text,
        )
        .wrapping(text::Wrapping::Word);
    let buttons = row![
        Space::new().width(Fill),
        action(l, "Cancel", p.muted, cat(CatalogMsg::CancelDelete)),
        action(l, "Delete", p.red, cat(CatalogMsg::ConfirmDelete)),
    ]
    .spacing(4);
    container(column![ask, buttons].spacing(4))
        .padding(pad(6.0, 10.0, 6.0, indent + 10.0))
        .width(Fill)
        .style(theme::card(p, theme::R_MD))
        .into()
}

/// A session row: select on press, `⋯` opens its actions.
pub(crate) fn session<'a>(
    app: &'a App,
    l: Look,
    s: &'a SessionRow,
    indent: f32,
    render_editor: bool,
) -> Element<'a, Message> {
    let p = l.pal;
    if render_editor
        && let Some((_, value)) = app.layers.session_rename().filter(|(id, _)| *id == s.id)
    {
        return rename(l, value, indent);
    }
    let selected = app.active == Some(s.id);
    let color = match (selected, s.archived) {
        (true, _) => p.text,
        (false, true) => p.faint,
        (false, false) => p.muted,
    };
    let shown = crate::labels::session_label(&app.model, s, false);
    let mut name = l.label(shown.clone(), 13.0, color);
    if selected {
        name = name.font(MEDIUM);
    }
    let running = s.status == SessionStatus::Running;
    let work = app
        .model
        .transcript(s.id)
        .and_then(client_state::view::WorkStatus::of);
    let label = work.and_then(|status| status.phase).map_or_else(
        || {
            client_present::session_status(s.status)
                .headline
                .into_owned()
        },
        |phase| client_present::turn_phase(phase).headline.into_owned(),
    );
    let dot = l.status_dot(status_color(p, s.status), 6.0, running);
    let dot = l.tip(
        container(dot).width(12).center_x(12),
        label.clone(),
        None,
        iced::widget::tooltip::Position::Bottom,
    );
    let mut line = row![
        Space::new().width(indent),
        dot,
        container(name.wrapping(text::Wrapping::None))
            .width(Fill)
            .clip(true),
    ]
    .spacing(6)
    .align_y(Center);
    if running && selected {
        line = line.push(l.label(label, 10.5, p.faint));
    }
    if s.archived {
        line = line.push(l.label("archived", 10.5, p.faint));
    }
    if s.pending_approvals > 0 {
        line = line.push(l.label(s.pending_approvals.to_string(), 11.0, p.amber));
    }
    let b = button(line)
        .width(Fill)
        .padding([5, 4])
        .style(theme::nav(p, selected))
        .on_press(Message::SelectSession(s.id));
    let base = if selected {
        p.active
    } else {
        Color::TRANSPARENT
    };
    let hover = if selected { p.active } else { p.hover };
    let open = render_editor && app.layers.session_menu().copied() == Some(s.id);
    let more = l.icon_btn(Icon::Sliders, 12.0, open, cat(CatalogMsg::Menu(s.id)));
    let head = row![l.fx(b, base, hover, theme::R_MD), more]
        .spacing(2)
        .align_y(Center);
    let mut col = column![crate::app::layers::gate(
        head.into(),
        app.layers.inline().is_none()
    )]
    .spacing(2);
    if open {
        col = col.push(menu(l, s, indent));
    }
    if render_editor && app.layers.delete_session().copied() == Some(s.id) {
        col = col.push(confirm(l, &shown, indent));
    }
    col.into()
}
