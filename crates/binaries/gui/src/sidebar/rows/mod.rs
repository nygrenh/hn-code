//! One session row with its action menu, inline rename and delete confirmation.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::{Control, Type};

use crate::ui::Spacing;

use client_state::view::{SessionRow, SessionStatus, WorkStatus};
use iced::widget::{Space, column, container, row};
use iced::{Center, Color, Element, Fill};

use crate::app::{App, CommandId, Message};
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
            Action::new(
                client_present::scratch_title(),
                ActionKind::Ghost,
                ActionState::Enabled(CommandId::ScratchFiles(session.id).press()),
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

/// Quiet trailing status: a dot and words for working, needs you, a plan and failed; a bare dot for new.
fn badge<'a>(app: &App, l: Ctx, session: &SessionRow) -> Option<Element<'a, Message>> {
    let work = app.model.transcript(session.id).and_then(WorkStatus::of);
    let waiting = session.pending_approvals > 0 || work.is_some_and(|w| w.waiting_on.is_some());
    let status = if waiting && session.status != SessionStatus::Error {
        SessionStatus::AwaitingApproval
    } else {
        session.status
    };
    let (word, color) = match client_present::session_badge(status) {
        Some(word) => (word, status_color(l.pal, status)),
        None if app.plans.is_ready(session.id) => (client_present::plan_ready(), l.pal.amber),
        None if session.archived => ("Archived", l.pal.faint),
        // Finished while the user was elsewhere: a quiet dot, no word.
        None if app.feedback.is_unseen(session.id) => {
            let dot = l.status_dot(l.pal.accent, Control::Dot, false);
            return Some(Tip::new("Finished while you were away").wrap(l, dot));
        }
        None => return None,
    };
    let mut tip = word.to_owned();
    if session.pending_approvals > 0 {
        let count = crate::approvals::badge_text(session.pending_approvals as usize);
        tip = format!("{tip}, {count}");
    }
    let body = row![
        l.status_dot(color, Control::Dot, status == SessionStatus::Running),
        Line::new(l, word).size(Type::Micro).color(l.pal.muted),
    ]
    .spacing(l.space(Spacing::Xs))
    .align_y(Center);
    Some(Tip::new(tip).wrap(l, body.into()))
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
        && let Some(edit) = app
            .layers
            .session_rename()
            .filter(|edit| edit.target == s.id)
    {
        return app.layers.inline_widget(rename(l, &edit.name, indent));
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
    let head = row![Space::new().width(indent), action]
        .push(badge(app, l, s))
        .push(more)
        .spacing(l.space(Spacing::Xs))
        .align_y(Center);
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
