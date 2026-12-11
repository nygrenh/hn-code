//! The conversation pane: the active branch's transcript and the composer.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use client_state::view::{SessionView, SyncState};
use iced::widget::{Space, column, container, keyed_column, row, stack};
use iced::{Center, Element, Fill};

use crate::anim::{ease_out, reveal};
use crate::app::{App, Message, layers::gate};
use crate::icons::{Icon, icon};
use crate::theme::{self, alpha};
use crate::ui::Submit;
use crate::ui::{
    Action, ActionBar, ActionKind, ActionState, Ctx, Editor, EditorHeight, EditorState, Line,
    SEMIBOLD, TipPosition,
};

pub(crate) mod branch;
pub(crate) mod ending;
mod entries;
pub(crate) mod inline;
pub(crate) mod keys;
mod pickers;
pub(crate) mod tool;

/// Transcript scrollable id.
pub(crate) const LIST_ID: &str = "transcript";
/// Composer id.
pub(crate) const INPUT_ID: &str = "composer";
/// Edit-and-resend editor id.
pub(crate) const EDIT_ID: &str = "edit-resend";
const COLUMN_W: f32 = 760.0;

fn empty<'a>(l: Ctx, title: &'a str, hint: &'a str) -> Element<'a, Message> {
    let p = l.pal;
    container(
        column![
            container(icon(Icon::Sparkles, 22.0, p.accent))
                .center(52)
                .style(theme::pill(p.accent_soft(), 16.0)),
            l.label(title, 20.0, p.text).font(SEMIBOLD),
            l.label(hint, 13.5, p.muted),
        ]
        .spacing(Spacing::Md.pixels())
        .align_x(Center),
    )
    .center(Fill)
    .into()
}

fn transcript<'a>(app: &'a App, l: Ctx, view: &'a SessionView) -> Element<'a, Message> {
    let p = l.pal;
    let cx = entries::TranscriptCtx {
        look: l,
        session: view.session,
        toggled: &app.toggled,
        layers: &app.layers,
        model: &app.model,
        connected: app.sink.is_some(),
        view,
        work: client_state::view::WorkStatus::of(view),
        regenerate: branch::regenerate_target(view),
        edit: app.layers.resend(),
    };
    let turns = keyed_column(view.active_turns().map(|t| {
        let key = keys::TurnKey {
            session: view.session,
            turn: t.id,
        };
        (key, entries::turn(cx, t))
    }))
    .spacing(Spacing::Xl.pixels());
    let list = crate::ui::Scroll::new(
        l,
        container(
            container(turns)
                .max_width(COLUMN_W)
                .padding([Spacing::Xl.pixels(), Spacing::Xl.pixels()]),
        )
        .center_x(Fill),
    )
    .id(LIST_ID)
    .on_scroll(|v| {
        let max = (v.content_bounds().height - v.bounds().height).max(0.0);
        Message::ChatScrolled(v.absolute_offset().y, max)
    })
    .height(Fill);
    let mut layers: Vec<Element<'a, Message>> = vec![list.into()];
    // Session switch: the new transcript fades in from the background.
    if app.switch_t < 1.0 {
        let veil = alpha(p.bg, 1.0 - ease_out(app.switch_t));
        layers.push(
            container(Space::new())
                .width(Fill)
                .height(Fill)
                .style(theme::flat(veil))
                .into(),
        );
    }
    let pill = Action::new(
        "Jump to latest",
        ActionKind::Secondary,
        ActionState::Enabled(Message::JumpLatest),
    )
    .icon(Icon::ArrowDown)
    .view(l);
    let live = view.sync == SyncState::Live;
    layers.push(gate(
        container(reveal(pill, live && !app.follow, l.reduce))
            .width(Fill)
            .height(Fill)
            .align_x(Center)
            .align_y(iced::alignment::Vertical::Bottom)
            .padding(iced::padding::bottom(Spacing::Md.pixels()))
            .into(),
        app.layers.inline().is_none(),
    ));
    stack(layers).into()
}

fn composer<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    let p = l.pal;
    let input = Editor::new(
        l,
        &app.input,
        EditorState::Editable(Box::new(Message::Edit)),
    )
    .id(INPUT_ID)
    .placeholder("Ask anything, or describe a change…")
    .height(EditorHeight::Composer)
    .submit(Submit::Enter, crate::app::CommandId::Send.press());
    let mut toolbar = row![
        pickers::view(app, l),
        Space::new().width(Fill),
        Line::new(l, app.composer_status())
            .size(11.5)
            .color(p.muted),
    ]
    .spacing(Spacing::Sm.pixels())
    .align_y(Center);
    if app.can_stop() {
        toolbar =
            toolbar.push(app.command_icon(crate::app::CommandId::Stop, l, false, TipPosition::Top));
    }
    toolbar =
        toolbar.push(app.command_icon(crate::app::CommandId::Send, l, false, TipPosition::Top));
    let body = container(column![drafts(app, l), input, toolbar].spacing(Spacing::Sm.pixels()))
        .padding(Spacing::Md.pixels())
        .style(theme::composer(p, true));
    let body = crate::ui::shadowed(body, theme::composer_shadow(p), 16.0);
    container(body)
        .max_width(COLUMN_W)
        .padding(iced::padding::horizontal(Spacing::Xl.pixels()))
        .into()
}

fn drafts<'a>(app: &'a App, l: Ctx) -> Option<Element<'a, Message>> {
    use client_state::view::{DraftFailure, IntentFailure};
    let session = app.active?;
    let mut drafts = app.model.failed_drafts(session).peekable();
    drafts.peek()?;
    let muted = l.pal.muted;
    let mut rows = column![].spacing(Spacing::Sm.pixels());
    for draft in drafts {
        let reason = match &draft.failure {
            DraftFailure::Failed(failure) => crate::errors::human_failure(failure),
            DraftFailure::Uncertain => {
                "Delivery is unconfirmed. The message may still be sent.".into()
            }
            DraftFailure::Conflict(problem) => {
                crate::errors::human_failure(&IntentFailure::Conflict(problem.clone()))
            }
        };
        let id = draft.intent;
        let copy = if app.input.text().trim().is_empty() {
            ActionState::Enabled(Message::RestoreDraft { session, draft: id })
        } else {
            ActionState::Disabled(client_present::Wording::label(
                "Clear the composer before restoring this message",
            ))
        };
        let discard = if app.sink.is_some() {
            ActionState::Enabled(Message::DiscardDraft { session, draft: id })
        } else {
            ActionState::Disabled(client_present::Wording::label(
                "Connect hn-code before discarding this message",
            ))
        };
        let row = column![
            crate::ui::para(l, reason, 11.5, muted),
            ActionBar::new(
                l,
                Line::new(l, draft.text.as_ref()).size(11.5),
                [
                    Action::new("Copy to composer", ActionKind::Secondary, copy),
                    Action::new("Discard copy", ActionKind::Ghost, discard),
                ]
            ),
        ];
        rows = rows.push(crate::app::layers::item_gate(
            row.into(),
            format!("failed-draft:{}:{}:{id:?}", session.master(), session.id()),
        ));
    }
    Some(crate::ui::Scroll::new(l, rows).max_height(160.0).into())
}

/// The pane body for the active session.
pub(crate) fn view<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    let main = match app.active {
        None if app.no_master() => container(
            column![
                empty(
                    l,
                    "Connect to a master",
                    "A master stores your projects and runs sessions."
                ),
                Action::new(
                    "Connect",
                    ActionKind::Primary,
                    ActionState::Enabled(crate::app::CommandId::AddMaster.press())
                )
                .view(l),
            ]
            .spacing(Spacing::Sm.pixels())
            .align_x(Center),
        )
        .center(Fill)
        .into(),
        None if app.model.list.sessions.is_empty() => {
            empty(l, "No sessions yet", "Start a session from the sidebar.")
        }
        None => empty(
            l,
            "No session selected",
            "Pick a session in the sidebar or the palette.",
        ),
        Some(id) => match app.model.transcript(id) {
            Some(view) if view.turns.is_empty() => empty(
                l,
                "What are we building?",
                "Ask a question, describe a change, or paste an error.",
            ),
            Some(view) => transcript(app, l, view),
            None => empty(
                l,
                "Transcript not loaded",
                "The conversation appears after the session connects.",
            ),
        },
    };
    column![
        main,
        container(gate(composer(app, l), app.layers.inline().is_none()))
            .center_x(Fill)
            .padding(iced::padding::bottom(Spacing::Lg.pixels()))
    ]
    .into()
}
