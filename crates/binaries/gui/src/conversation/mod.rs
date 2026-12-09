//! The conversation pane: the active branch's transcript and the composer.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{SessionView, SyncState};
use iced::keyboard::{Key, key::Named};
use iced::widget::text_editor::{Binding, KeyPress, Status};
use iced::widget::{
    Space, button, column, container, keyed_column, row, scrollable, stack, text_editor,
};
use iced::{Center, Element, Fill};

use crate::anim::{ease_out, reveal};
use crate::app::{App, Message, layers::gate};
use crate::icons::{Icon, icon};
use crate::theme::{self, alpha};
use crate::ui::{Look, SEMIBOLD, pad};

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

fn empty<'a>(l: Look, title: &'a str, hint: &'a str) -> Element<'a, Message> {
    let p = l.pal;
    container(
        column![
            container(icon(Icon::Sparkles, 22.0, p.accent))
                .center(52)
                .style(theme::pill(p.accent_soft(), 16.0)),
            l.label(title, 20.0, p.text).font(SEMIBOLD),
            l.label(hint, 13.5, p.muted),
        ]
        .spacing(8)
        .align_x(Center),
    )
    .center(Fill)
    .into()
}

fn transcript<'a>(app: &'a App, l: Look, view: &'a SessionView) -> Element<'a, Message> {
    let p = l.pal;
    let cx = entries::Ctx {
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
    .spacing(22);
    let bar = scrollable::Scrollbar::new()
        .width(6)
        .scroller_width(6)
        .margin(2);
    let list = scrollable(
        container(container(turns).max_width(COLUMN_W).padding([24, 24])).center_x(Fill),
    )
    .id(LIST_ID)
    .style(theme::scrollbar(p))
    .direction(scrollable::Direction::Vertical(bar))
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
    let pill = container(
        button(
            row![
                icon(Icon::ArrowDown, 13.0, p.text),
                l.label("Jump to latest", 12.5, p.text)
            ]
            .spacing(6)
            .align_y(Center),
        )
        .padding([5, 12])
        .style(theme::ghost(p, false, 100.0))
        .on_press(Message::JumpLatest),
    )
    .style(theme::bordered(p, p.raised, 100.0));
    let live = view.sync == SyncState::Live;
    layers.push(gate(
        container(reveal(pill, live && !app.follow, l.reduce))
            .width(Fill)
            .height(Fill)
            .align_x(Center)
            .align_y(iced::alignment::Vertical::Bottom)
            .padding(pad(0.0, 0.0, 10.0, 0.0))
            .into(),
        app.layers.inline().is_none(),
    ));
    stack(layers).into()
}

/// Enter sends; Shift+Enter breaks the line.
fn composer_keys(press: KeyPress) -> Option<Binding<Message>> {
    let plain_enter = crate::app::CommandId::Send.matches_key(press.key.as_ref(), press.modifiers)
        && matches!(press.status, Status::Focused { .. });
    if plain_enter {
        return Some(Binding::Custom(crate::app::CommandId::Send.press()));
    }
    Binding::from_key_press(press)
}

fn round_btn<'a>(
    l: Look,
    glyph: Icon,
    fill: iced::Color,
    on: Option<Message>,
) -> Element<'a, Message> {
    let p = l.pal;
    let color = if on.is_some() { p.on_accent } else { p.faint };
    let bg = if on.is_some() { fill } else { p.active };
    button(container(icon(glyph, 15.0, color)).center(30))
        .padding(0)
        .style(move |_, _| button::Style {
            background: Some(bg.into()),
            border: iced::border::rounded(100),
            ..Default::default()
        })
        .on_press_maybe(on)
        .into()
}

fn composer<'a>(app: &'a App, l: Look) -> Element<'a, Message> {
    use iced::widget::tooltip::Position::Top;
    let p = l.pal;
    let input = text_editor(&app.input)
        .id(INPUT_ID)
        .placeholder("Ask anything, or describe a change…")
        .on_action(Message::Edit)
        .key_binding(composer_keys)
        .size(l.ui(14.0))
        .line_height(1.5)
        .padding([6, 4])
        .min_height(48)
        .max_height(220)
        .style(theme::editor(p));
    let send = round_btn(
        l,
        Icon::ArrowUp,
        p.accent,
        app.can_send()
            .then_some(crate::app::CommandId::Send.press()),
    );
    let mut toolbar = row![
        pickers::view(app, l),
        Space::new().width(Fill),
        l.label(app.composer_status(), 11.5, p.faint),
        Space::new().width(4),
    ]
    .spacing(6)
    .align_y(Center);
    if app.can_stop() {
        let stop = round_btn(
            l,
            Icon::Square,
            p.red,
            Some(crate::app::CommandId::Stop.press()),
        );
        toolbar = toolbar.push(l.tip(stop, "Stop work", crate::app::CommandId::Stop.hint(), Top));
    }
    let hint = if app.sink.is_some() {
        "Send (Enter); Shift Enter for a new line"
    } else {
        "Sending needs a running client"
    };
    toolbar = toolbar.push(l.tip(send, hint, crate::app::CommandId::Send.hint(), Top));
    let body = container(column![drafts(app, l), input, toolbar].spacing(4))
        .padding(iced::Padding {
            top: 10.0,
            right: 10.0,
            bottom: 8.0,
            left: 12.0,
        })
        .style(theme::composer(p, true));
    let body = crate::ui::shadowed(body, theme::composer_shadow(p), 16.0);
    container(body).max_width(COLUMN_W).padding([0, 24]).into()
}

fn drafts<'a>(app: &'a App, l: Look) -> Option<Element<'a, Message>> {
    use client_state::view::{DraftFailure, IntentFailure};
    let session = app.active?;
    let mut drafts = app.model.failed_drafts(session).peekable();
    drafts.peek()?;
    let muted = l.pal.muted;
    let mut rows = column![].spacing(4);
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
        let preview: String = draft.text.chars().take(100).collect();
        let id = draft.intent;
        let copy = button(l.label("Copy to composer", 11.5, muted)).on_press_maybe(
            app.input
                .text()
                .trim()
                .is_empty()
                .then_some(Message::RestoreDraft { session, draft: id }),
        );
        let discard = button(l.label("Discard copy", 11.5, muted)).on_press_maybe(
            app.sink
                .is_some()
                .then_some(Message::DiscardDraft { session, draft: id }),
        );
        rows = rows.push(column![
            l.label(reason, 11.5, muted),
            l.label(preview, 11.5, muted),
            row![copy, discard].spacing(4),
        ]);
    }
    Some(container(scrollable(rows)).max_height(160).into())
}

/// The pane body for the active session.
pub(crate) fn view<'a>(app: &'a App, l: Look) -> Element<'a, Message> {
    let main = match app.active {
        None if app.no_master() => empty(
            l,
            "No master paired",
            "Pair one with `hn-code masters add <invite>` in a terminal, then reopen hn-code.",
        ),
        None if app.model.list.sessions.is_empty() => empty(
            l,
            "No sessions yet",
            "Sessions of connected masters appear here (try --demo).",
        ),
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
                "It opens once the session is subscribed.",
            ),
        },
    };
    column![
        main,
        container(gate(composer(app, l), app.layers.inline().is_none()))
            .center_x(Fill)
            .padding(pad(0.0, 0.0, 16.0, 0.0))
    ]
    .into()
}
