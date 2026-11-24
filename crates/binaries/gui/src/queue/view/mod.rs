//! The queue pane body: the conflict banner over the lanes.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{button, column, container, scrollable};
use iced::{Color, Element, Fill};

use crate::app::{App, Message};
use crate::theme;
use crate::ui::Look;

use super::{QueueMsg, lanes};

mod banner;
mod lane;

fn msg(m: QueueMsg) -> Message {
    Message::Queue(m)
}

fn empty<'a>(l: Look, text: &'a str) -> Element<'a, Message> {
    container(l.label(text, 13.0, l.pal.faint))
        .center(Fill)
        .into()
}

/// A small text button; disabled without a message.
pub(super) fn text_btn<'a>(
    l: Look,
    label: &'a str,
    color: Color,
    on: Option<Message>,
) -> Element<'a, Message> {
    button(l.label(label, 12.0, color))
        .padding([2, 8])
        .style(theme::outline(l.pal))
        .on_press_maybe(on)
        .into()
}

/// The pane body for the selected session.
pub(crate) fn view<'a>(app: &'a App, l: Look) -> Element<'a, Message> {
    let Some(session) = app.active else {
        return empty(l, "Select a session to see its queue.");
    };
    if app.sink.is_none() {
        return empty(l, "The queue is shown while the client runs.");
    }
    let Some(view) = app.model.queue(session).filter(|v| v.loaded) else {
        return empty(l, "Loading the queue…");
    };
    let mut body = column![].spacing(12).padding(10);
    if let Some(banner) = banner::banner(app, l, view) {
        body = body.push(banner);
    }
    let shown = lanes(view);
    if shown.is_empty() {
        body = body.push(l.label("Nothing queued.", 13.0, l.pal.faint));
    }
    for lane in shown {
        body = body.push(lane::lane_view(app, l, session, lane));
    }
    scrollable(body)
        .style(theme::scrollbar(l.pal))
        .height(Fill)
        .into()
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
