//! The composer's mode and model chips, filled from what the master reported.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use iced::widget::row;
use iced::{Center, Element};

use crate::app::{App, Message};
use crate::icons::Icon;
use crate::projects::{CatalogMsg, ModeChoice, ProfileChoice};
use crate::ui::{Ctx, select_chip};

/// Model, mode and permission chips for the active session, collapsed to icons
/// as asked; the session mode as plain text until the master reported its modes.
pub(super) fn view<'a>(
    app: &'a App,
    l: Ctx,
    icons: bool,
    permission_icon: bool,
) -> Element<'a, Message> {
    let Some(session) = app.active else {
        return row![].into();
    };
    let mut line = row![].spacing(l.space(Spacing::Xs)).align_y(Center);
    let (profiles, profile) = app.profile_picker();
    if !profiles.is_empty() {
        let default = app.default_profile_name();
        let face = |choice: &ProfileChoice| match choice {
            ProfileChoice::Default => default
                .clone()
                .unwrap_or_else(|| client_present::session_model().to_owned()),
            ProfileChoice::Profile(_, label) => label.clone(),
        };
        line = line.push(
            select_chip(
                client_present::model_picker(),
                profiles,
                Some(&profile),
                ToString::to_string,
                face,
                move |choice| Message::Catalog(CatalogMsg::PickProfile(session, choice)),
                client_present::Wording::label("No model profiles are configured"),
            )
            .icon(Icon::Sparkles)
            .icon_only(icons)
            .view(l),
        );
    }
    line = line.push(super::context::view(app, l));
    let (modes, mode) = app.mode_picker();
    if modes.is_empty() {
        if let ModeChoice::Mode(current) = mode {
            line = line.push(
                crate::ui::Chip::new(
                    crate::labels::mode_name(current),
                    crate::ui::ActionState::Pending,
                )
                .icon(Icon::Pencil)
                .icon_only(icons)
                .view(l),
            );
        }
    } else {
        let face = |choice: &ModeChoice| match choice {
            ModeChoice::Mode(mode) => crate::labels::mode_name(*mode),
            ModeChoice::Default => client_present::mode_picker().to_owned(),
        };
        line = line.push(
            select_chip(
                client_present::mode_picker(),
                modes,
                Some(&mode),
                ToString::to_string,
                face,
                move |choice| Message::Catalog(CatalogMsg::PickMode(session, choice)),
                client_present::Wording::label("No working modes were reported"),
            )
            .icon(Icon::Pencil)
            .icon_only(icons)
            .view(l),
        );
    }
    if matches!(mode, ModeChoice::Mode(client_state::view::Mode::Agent))
        && let Some(now) = app.session_permissions()
    {
        let words = client_present::session_permissions_chip(now);
        let tone = if now.run_commands == client_state::view::Permission::Allow {
            crate::ui::Tone::Warning
        } else {
            crate::ui::Tone::Neutral
        };
        line = line.push(
            crate::ui::Chip::new(
                words.headline.into_owned(),
                crate::ui::ActionState::Enabled(Message::Catalog(CatalogMsg::Wizard(
                    crate::projects::wizard::WizardMsg::Open(session),
                ))),
            )
            .icon(Icon::Shield)
            .icon_only(permission_icon)
            .tone(tone)
            .view(l),
        );
    }
    line.into()
}
