//! The composer's mode and model pickers, filled from what the master reported.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use iced::widget::row;
use iced::{Center, Element};

use crate::app::{App, Message};
use crate::projects::{CatalogMsg, ModeChoice};
use crate::ui::Ctx;

/// Mode and model pickers for the active session; the session mode as plain
/// text until the master reported its modes.
pub(super) fn view<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    let p = l.pal;
    let Some(session) = app.active else {
        return row![].into();
    };
    let mut line = row![].spacing(l.space(Spacing::Sm)).align_y(Center);
    let (modes, mode) = app.mode_picker();
    if modes.is_empty() {
        if let ModeChoice::Default(Some(current)) = mode {
            line = line.push(l.mono(crate::labels::mode_name(current), Type::Caption, p.muted));
        }
    } else {
        line = line.push(crate::ui::select(
            l,
            "Working mode",
            modes,
            Some(&mode),
            ToString::to_string,
            move |choice| Message::Catalog(CatalogMsg::PickMode(session, choice)),
            client_present::Wording::label("No working modes were reported"),
        ));
    }
    let (profiles, profile) = app.profile_picker();
    if !profiles.is_empty() {
        line = line.push(crate::ui::select(
            l,
            "Model profile",
            profiles,
            Some(&profile),
            ToString::to_string,
            move |choice| Message::Catalog(CatalogMsg::PickProfile(session, choice)),
            client_present::Wording::label("No model profiles are configured"),
        ));
    }
    line.into()
}
