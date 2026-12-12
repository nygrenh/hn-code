//! Each master's listed profiles, with key replacement.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use client_state::re_exports::MasterId;
use client_state::view::ProfileView;
use iced::Element;
use iced::widget::column;

use crate::app::{App, LayerId, Message};
use crate::icons::Icon;
use crate::ui::{Action, ActionBar, ActionKind, ActionState, Ctx, EmptyState, Line, ListRow, Tip};

use super::super::ProfilesMsg;
use super::msg;

fn profile_line<'a>(
    app: &'a App,
    l: Ctx,
    owner: LayerId,
    master: MasterId,
    profile: &'a ProfileView,
) -> Element<'a, Message> {
    let key = if profile.has_secret {
        "API key stored"
    } else {
        "No API key"
    };
    let id = *profile.id.id();
    let editing = app
        .layers
        .profiles()
        .and_then(|form| form.editing.as_ref())
        .is_some_and(|edit| edit.original.id == profile.id);
    let mut actions = Vec::new();
    if app.sink.is_some() {
        if !editing {
            actions.push(Action::new(
                "Edit",
                ActionKind::Primary,
                ActionState::Enabled(msg(ProfilesMsg::EditStart(owner, master, id))),
            ));
        }
        actions.push(Action::new(
            "Replace key",
            ActionKind::Secondary,
            ActionState::Enabled(msg(ProfilesMsg::RekeyFrom(owner, master, id))),
        ));
    }
    let kind = super::super::kind::label(app.catalog.offers.get(&master), profile.provider.kind());
    let body = ListRow::new(l, client_present::profile_name(&profile.name), actions)
        .meta(format!("{kind} · {}", profile.model))
        .badge(key);
    crate::app::layers::item_gate(body.into(), format!("profile:{master}:{id}"))
}

pub(super) fn list<'a>(app: &'a App, l: Ctx, owner: LayerId) -> Element<'a, Message> {
    let mut col = column![].spacing(Spacing::Sm.pixels());
    for master in &app.model.masters {
        let reload = msg(ProfilesMsg::Refresh(master.id));
        let refresh = Action::icon_only(
            Icon::Refresh,
            Tip::new("Refresh model profiles"),
            ActionKind::Ghost,
            ActionState::Enabled(reload.clone()),
        )
        .id(format!("refresh-profiles:{}", master.id));
        let offer = app.catalog.offers.get(&master.id);
        let profiles = offer
            .map(|offer| offer.profiles.as_slice())
            .unwrap_or_default();
        let body = (!profiles.is_empty()).then(|| {
            column(
                profiles
                    .iter()
                    .map(|profile| profile_line(app, l, owner, master.id, profile)),
            )
            .into()
        });
        let remote = app.profile_count_remote(master.id);
        col = col.push(ActionBar::new(
            l,
            Line::new(l, crate::labels::master_label(&app.model, master.id)),
            [refresh],
        ));
        col = col.push(
            EmptyState::of(
                &remote,
                client_present::Wording::label("No model profiles yet"),
                reload,
            )
            .view(l, body),
        );
    }
    col.into()
}
