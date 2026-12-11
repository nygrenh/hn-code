//! One session row with its action menu, inline rename and delete confirmation.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use client_state::view::{SessionRow, SessionStatus};
use iced::widget::{Space, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::icons::Icon;
use crate::projects::CatalogMsg;
use crate::ui::{Action, ActionBar, ActionKind, ActionState, Ctx, Field, FieldState, Line, Tip};

use super::status_color;

fn cat(m: CatalogMsg) -> Message {
    Message::Catalog(m)
}

fn rename<'a>(l: Ctx, value: &'a str, indent: f32) -> Element<'a, Message> {
    let field = Field::new(
        l,
        "Session title",
        "",
        value,
        FieldState::Editable(Box::new(|s| cat(CatalogMsg::RenameInput(s)))),
    )
    .id(crate::projects::RENAME_ID)
    .on_submit(cat(CatalogMsg::RenameSubmit));
    container(column![
        field,
        ActionBar::new(
            l,
            Line::new(l, ""),
            [
                Action::new(
                    "Save",
                    ActionKind::Primary,
                    ActionState::Enabled(cat(CatalogMsg::RenameSubmit))
                ),
                Action::new(
                    "Cancel",
                    ActionKind::Secondary,
                    ActionState::Enabled(cat(CatalogMsg::RenameCancel))
                ),
            ]
        ),
    ])
    .padding(iced::padding::left(indent))
    .into()
}

fn menu<'a>(ctx: Ctx, session: &SessionRow, indent: f32) -> Element<'a, Message> {
    let (label, archive) = if session.archived {
        ("Unarchive", CatalogMsg::Unarchive(session.id))
    } else {
        ("Archive", CatalogMsg::Archive(session.id))
    };
    container(ActionBar::new(
        ctx,
        Line::new(ctx, ""),
        [
            Action::new(
                "Rename",
                ActionKind::Secondary,
                ActionState::Enabled(cat(CatalogMsg::StartRename(session.id))),
            ),
            Action::new(label, ActionKind::Ghost, ActionState::Enabled(cat(archive))),
            Action::new(
                "Delete…",
                ActionKind::Danger,
                ActionState::Enabled(cat(CatalogMsg::Delete(session.id))),
            ),
        ],
    ))
    .padding(iced::padding::left(indent))
    .into()
}

fn confirm<'a>(ctx: Ctx, name: &str, indent: f32) -> Element<'a, Message> {
    let ask = format!("Delete “{name}” with its worktree and history?");
    container(column![
        crate::ui::para(ctx, ask, 12.0, ctx.pal.text),
        ActionBar::new(
            ctx,
            Line::new(ctx, ""),
            [
                Action::new(
                    "Delete",
                    ActionKind::Danger,
                    ActionState::Enabled(cat(CatalogMsg::ConfirmDelete))
                ),
                Action::new(
                    "Cancel",
                    ActionKind::Secondary,
                    ActionState::Enabled(cat(CatalogMsg::CancelDelete))
                ),
            ]
        ),
    ])
    .padding(iced::padding::left(indent))
    .into()
}

/// A session row: select on press, `⋯` opens its actions.
pub(crate) fn session<'a>(
    app: &'a App,
    l: Ctx,
    s: &'a SessionRow,
    indent: f32,
    render_editor: bool,
) -> Element<'a, Message> {
    let p = l.pal;
    if render_editor
        && let Some((_, value)) = app.layers.session_rename().filter(|(id, _)| *id == s.id)
    {
        return app.layers.inline_widget(rename(l, value, indent));
    }
    let selected = app.active == Some(s.id);
    let shown = crate::labels::session_label(&app.model, s, false);
    let work = app
        .model
        .transcript(s.id)
        .and_then(client_state::view::WorkStatus::of);
    let status = work.and_then(|status| status.phase).map_or_else(
        || {
            client_present::session_status(s.status)
                .headline
                .into_owned()
        },
        |phase| client_present::turn_phase(phase).headline.into_owned(),
    );
    let mut meta = vec![status];
    if s.archived {
        meta.push("Archived".into());
    }
    if s.pending_approvals > 0 {
        meta.push(crate::approvals::badge_text(s.pending_approvals as usize));
    }
    let label = meta.join(" · ");
    let open = render_editor && app.layers.session_menu().copied() == Some(s.id);
    let action = Action::new(
        shown.clone(),
        ActionKind::Ghost,
        ActionState::Enabled(Message::SelectSession(s.id)),
    )
    .selected(selected)
    .width(Fill)
    .view(l);
    let more = Action::icon_only(
        Icon::Sliders,
        Tip::new("Session actions"),
        ActionKind::Ghost,
        ActionState::Enabled(cat(CatalogMsg::Menu(s.id))),
    )
    .selected(open)
    .view(l);
    let head = column![
        row![Space::new().width(indent), action, more].align_y(Center),
        row![
            Space::new().width(indent),
            l.status_dot(
                status_color(p, s.status),
                6.0,
                s.status == SessionStatus::Running
            ),
            Line::new(l, label).size(10.5).color(p.muted),
        ]
        .spacing(Spacing::Xs.pixels())
        .align_y(Center),
    ];
    let mut col = column![crate::app::layers::gate(
        head.into(),
        app.layers.inline().is_none()
    )]
    .spacing(Spacing::Xs.pixels());
    if open {
        col = col.push(app.layers.inline_widget(menu(l, s, indent)));
    }
    if render_editor && app.layers.delete_session().copied() == Some(s.id) {
        col = col.push(app.layers.inline_widget(confirm(l, &shown, indent)));
    }
    crate::app::layers::item_gate(
        col.into(),
        format!("session:{}:{}", s.id.master(), s.id.id()),
    )
}
