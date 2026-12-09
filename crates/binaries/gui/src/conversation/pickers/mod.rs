//! The composer's mode and model pickers, filled from what the master reported.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::row;
use iced::{Center, Element};

use crate::app::{App, Message, pick_button};
use crate::projects::{CatalogMsg, ModeChoice};
use crate::ui::Look;

/// Mode and model pickers for the active session; the session mode as plain
/// text until the master reported its modes.
pub(super) fn view<'a>(app: &'a App, l: Look) -> Element<'a, Message> {
    let p = l.pal;
    let Some(session) = app.active else {
        return row![].into();
    };
    let mut line = row![].spacing(6).align_y(Center);
    let (modes, mode) = app.mode_picker();
    if modes.is_empty() {
        if let ModeChoice::Default(Some(current)) = mode {
            line = line.push(l.mono(crate::labels::mode_name(current), 11.5, p.muted));
        }
    } else {
        line = line.push(pick_button(
            l,
            "Working mode",
            modes,
            Some(&mode),
            move |choice| Message::Catalog(CatalogMsg::PickMode(session, choice)),
        ));
    }
    let (profiles, profile) = app.profile_picker();
    if !profiles.is_empty() {
        line = line.push(pick_button(
            l,
            "Model profile",
            profiles,
            Some(&profile),
            move |choice| Message::Catalog(CatalogMsg::PickProfile(session, choice)),
        ));
    }
    line.into()
}
