//! The conversation pane: the active branch's transcript and the composer.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{SessionView, SyncState};
use iced::widget::{Space, button, column, container, row, scrollable, stack, text_editor};
use iced::{Center, Element, Fill};

use crate::anim::{ease_out, reveal};
use crate::app::{App, Message};
use crate::icons::{Icon, icon};
use crate::theme::{self, alpha};
use crate::ui::{Look, SEMIBOLD, pad};

mod entries;
pub(crate) mod inline;

/// Transcript scrollable id.
pub(crate) const LIST_ID: &str = "transcript";
/// Composer id.
pub(crate) const INPUT_ID: &str = "composer";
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
    };
    let turns = column(view.active_turns().map(|t| entries::turn(cx, t))).spacing(22);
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
    layers.push(
        container(reveal(pill, live && !app.follow, l.reduce))
            .width(Fill)
            .height(Fill)
            .align_x(Center)
            .align_y(iced::alignment::Vertical::Bottom)
            .padding(pad(0.0, 0.0, 10.0, 0.0))
            .into(),
    );
    stack(layers).into()
}

fn composer<'a>(app: &'a App, l: Look) -> Element<'a, Message> {
    let p = l.pal;
    let input = text_editor(&app.input)
        .id(INPUT_ID)
        .placeholder("Ask anything, or describe a change…")
        .on_action(Message::Edit)
        .size(l.ui(14.0))
        .line_height(1.5)
        .padding([6, 4])
        .min_height(48)
        .max_height(220)
        .style(theme::editor(p));
    let mode = app
        .active
        .and_then(|id| app.model.transcript(id))
        .map_or_else(String::new, |v| v.mode.to_string());
    let send = container(icon(Icon::ArrowUp, 15.0, p.faint))
        .center(30)
        .style(theme::pill(p.active, 100.0));
    let toolbar = row![
        l.mono(mode, 11.5, p.muted),
        Space::new().width(Fill),
        l.label("Not connected to a master", 11.5, p.faint),
        Space::new().width(4),
        l.tip(
            send,
            "Sending needs a connected master",
            None,
            iced::widget::tooltip::Position::Top
        ),
    ]
    .spacing(6)
    .align_y(Center);
    let body = container(column![input, toolbar].spacing(4))
        .padding(iced::Padding {
            top: 10.0,
            right: 10.0,
            bottom: 8.0,
            left: 12.0,
        })
        .style(theme::composer(p, true));
    container(body).max_width(COLUMN_W).padding([0, 24]).into()
}

/// The pane body for the active session.
pub(crate) fn view<'a>(app: &'a App, l: Look) -> Element<'a, Message> {
    let main = match app.active {
        None if app.model.list.sessions.is_empty() => empty(
            l,
            "No sessions yet",
            "Connect a master to see its projects and sessions (try --demo).",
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
        container(composer(app, l))
            .center_x(Fill)
            .padding(pad(0.0, 0.0, 16.0, 0.0))
    ]
    .into()
}
