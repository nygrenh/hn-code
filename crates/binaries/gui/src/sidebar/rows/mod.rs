//! One session row with its action menu, inline rename and delete confirmation.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::{Control, Type};

use crate::ui::Spacing;

use client_state::view::{SessionRow, SessionStatus, TurnPhase, WorkStatus};
use iced::widget::{Space, column, container, row};
use iced::{Center, Color, Element, Fill};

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

fn confirm<'a>(
    ctx: Ctx,
    owner: crate::app::LayerId,
    name: &str,
    indent: f32,
) -> Element<'a, Message> {
    let ask = format!("Delete {name} and its history? Project files stay.");
    container(column![
        crate::ui::para(ctx, ask, Type::Small, ctx.pal.text),
        ActionBar::new(
            ctx,
            Line::new(ctx, ""),
            [
                Action::new(
                    "Delete",
                    ActionKind::Danger,
                    ActionState::Enabled(crate::app::layers::owned_action(
                        owner,
                        cat(CatalogMsg::ConfirmDelete)
                    ))
                ),
                Action::new(
                    "Cancel",
                    ActionKind::Secondary,
                    ActionState::Enabled(crate::app::layers::owned_action(
                        owner,
                        cat(CatalogMsg::CancelDelete)
                    ))
                ),
            ]
        ),
    ])
    .padding(iced::padding::left(indent))
    .into()
}

fn work_indicator(l: Ctx, work: WorkStatus) -> (Color, bool) {
    if work.waiting_on.is_some() {
        return (l.pal.amber, false);
    }
    match work.phase {
        Some(TurnPhase::AwaitingApproval | TurnPhase::Stopping) => (l.pal.amber, false),
        Some(TurnPhase::WaitingForWorkspace | TurnPhase::WaitingForResource) => {
            (l.pal.accent, false)
        }
        Some(
            TurnPhase::WaitingForModel
            | TurnPhase::Streaming
            | TurnPhase::RunningTool
            | TurnPhase::Unknown(_),
        )
        | None => (l.pal.accent, true),
    }
}

fn status_row<'a>(app: &App, l: Ctx, session: &SessionRow, indent: f32) -> Element<'a, Message> {
    let work = app.model.transcript(session.id).and_then(WorkStatus::of);
    let status = if session.pending_approvals > 0
        && matches!(
            session.status,
            SessionStatus::Running | SessionStatus::Queued
        ) {
        SessionStatus::AwaitingApproval
    } else {
        session.status
    };
    let wording = work.map_or_else(
        || client_present::session_status(status),
        |work| client_present::work_status(work, &l.clock.when(work.since)),
    );
    let (color, pulse) = work.map_or_else(
        || {
            (
                status_color(l.pal, status),
                status == SessionStatus::Running,
            )
        },
        |work| work_indicator(l, work),
    );
    let mut meta = vec![wording.headline.into_owned()];
    if session.archived {
        meta.push("Archived".into());
    }
    if session.pending_approvals > 0 {
        meta.push(crate::approvals::badge_text(
            session.pending_approvals as usize,
        ));
    }
    let label = meta.join(" · ");
    let tooltip = wording
        .detail
        .map_or_else(|| label.clone(), |detail| format!("{label}\n{detail}"));
    let status = row![
        l.status_dot(color, Control::Dot, pulse),
        Line::new(l, label).size(Type::Micro).color(l.pal.muted),
    ]
    .spacing(l.space(Spacing::Xxs))
    .align_y(Center);
    row![
        Space::new().width(indent),
        Tip::new(tooltip).wrap(l, status.into()),
    ]
    .align_y(Center)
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
    if render_editor
        && let Some((_, value)) = app.layers.session_rename().filter(|(id, _)| *id == s.id)
    {
        return app.layers.inline_widget(rename(l, value, indent));
    }
    let selected = app.active == Some(s.id);
    let shown = crate::labels::session_label(&app.model, s, false);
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
        status_row(app, l, s, indent),
    ];
    let mut col = column![crate::app::layers::gate(
        head.into(),
        app.layers.inline().is_none()
    )]
    .spacing(l.space(Spacing::Xxs));
    if open {
        col = col.push(app.layers.inline_widget(menu(l, s, indent)));
    }
    if render_editor
        && let Some(layer @ crate::app::Layer::DeleteSession(target)) = app.layers.inline()
        && **target == s.id
        && let Some(owner) = app.layers.id_of(layer)
    {
        let name = crate::app::layers::named_session(app, s.id);
        col = col.push(app.layers.inline_widget(confirm(l, owner, &name, indent)));
    }
    crate::app::layers::item_gate(
        col.into(),
        format!("session:{}:{}", s.id.master(), s.id.id()),
    )
}
