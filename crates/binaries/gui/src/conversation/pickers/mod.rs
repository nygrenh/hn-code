//! The composer's mode and model pickers, filled from what the master reported.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{pick_list, row};
use iced::{Center, Element};

use crate::app::{App, Message};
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
        line = line.push(
            pick_list(modes, Some(mode), move |choice| {
                Message::Catalog(CatalogMsg::PickMode(session, choice))
            })
            .text_size(l.ui(11.5))
            .padding([2, 8]),
        );
    }
    let (profiles, profile) = app.profile_picker();
    if !profiles.is_empty() {
        line = line.push(
            pick_list(profiles, Some(profile), move |choice| {
                Message::Catalog(CatalogMsg::PickProfile(session, choice))
            })
            .text_size(l.ui(11.5))
            .padding([2, 8]),
        );
    }
    line.into()
}
