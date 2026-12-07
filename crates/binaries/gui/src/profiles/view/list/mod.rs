//! Each master's listed profiles, with key replacement.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::ProfileView;
use iced::widget::{Space, button, column, row};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::icons::Icon;
use crate::theme;
use crate::ui::{Look, MEDIUM, SEMIBOLD};

use super::super::ProfilesMsg;
use super::msg;

fn profile_line<'a>(
    app: &'a App,
    l: Look,
    master: MasterId,
    profile: &'a ProfileView,
) -> Element<'a, Message> {
    let p = l.pal;
    let key = if profile.has_secret {
        "API key stored"
    } else {
        "no API key"
    };
    let rekey = app
        .profiles
        .as_ref()
        .and_then(|form| form.rekey.as_ref())
        .filter(|r| r.master == master && r.profile == *profile.id.id());
    let small = |label: &'a str, m: ProfilesMsg| {
        button(l.label(label, 11.5, p.muted))
            .padding([2, 7])
            .style(theme::ghost(p, false, theme::R_SM))
            .on_press(msg(m))
    };
    let id = *profile.id.id();
    let replace = (app.sink.is_some() && rekey.is_none())
        .then(|| small("Replace key", ProfilesMsg::RekeyStart(master, id)));
    let editing = app
        .profiles
        .as_ref()
        .and_then(|form| form.editing.as_ref())
        .is_some_and(|e| e.original.id == profile.id);
    let edit =
        (app.sink.is_some() && !editing).then(|| small("Edit", ProfilesMsg::EditStart(master, id)));
    let kind = super::super::kind::label(app.catalog.offers.get(&master), profile.provider.kind());
    let line = row![
        l.label(profile.name.as_str(), 13.0, p.text).font(MEDIUM),
        l.label(format!("{kind} · {}", profile.model), 12.0, p.muted),
        Space::new().width(Fill),
        l.label(key, 11.0, p.faint),
    ]
    .push(edit)
    .push(replace)
    .spacing(8)
    .align_y(Center);
    let mut out = column![line].spacing(4).padding([4, 4]);
    if let Some(rekey) = rekey {
        out = out.push(super::super::rekey::field(l, rekey));
    }
    out.into()
}

pub(super) fn list<'a>(app: &'a App, l: Look) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![].spacing(2);
    for master in &app.model.masters {
        let refresh = l.icon_btn(
            Icon::Refresh,
            12.0,
            false,
            msg(ProfilesMsg::Refresh(master.id)),
        );
        col = col.push(
            row![
                l.label(master.label.as_str(), 11.5, p.faint).font(SEMIBOLD),
                Space::new().width(Fill),
                refresh,
            ]
            .align_y(Center),
        );
        let offers = app.catalog.offers.get(&master.id);
        let profiles = offers.map(|o| o.profiles.as_slice()).unwrap_or_default();
        if matches!(
            app.profile_count_remote(master.id).fetch,
            client_state::view::Fetch::Failed(_)
        ) {
            col = col.push(l.label(
                "Could not read the profiles; refresh to try again",
                12.0,
                p.red,
            ));
        } else if profiles.is_empty() {
            col = col.push(l.label("No model profiles yet", 12.0, p.faint));
        }
        for profile in profiles {
            col = col.push(profile_line(app, l, master.id, profile));
        }
    }
    col.into()
}
