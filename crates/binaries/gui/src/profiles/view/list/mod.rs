//! Each master's listed profiles, with key replacement.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use client_state::re_exports::MasterId;
use client_state::view::{LocalModelListStatus, ModelServerView, ProfileView, ProviderKind};
use iced::Element;
use iced::widget::{column, text};

use crate::app::{App, LayerId, Message};
use crate::icons::Icon;
use crate::model_servers::ServerMsg;
use crate::ui::{
    Action, ActionBar, ActionKind, ActionState, Ctx, EmptyState, Line, ListRow, Tip, section,
};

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
        if profile.provider.kind() == ProviderKind::OpenAi {
            let pending = app
                .layers
                .profiles()
                .and_then(|form| form.local_model_check.as_ref())
                .is_some_and(|check| check.asked.is_some());
            if !pending {
                actions.push(Action::new(
                    "Check models",
                    ActionKind::Secondary,
                    ActionState::Enabled(msg(ProfilesMsg::CheckModels(owner, master, id))),
                ));
            }
        }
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
    let mut body = column![
        ListRow::new(l, client_present::profile_name(&profile.name), actions)
            .meta(format!("{kind}, {}", profile.model))
            .badge(key)
    ];
    if let Some(check) = app
        .layers
        .profiles()
        .and_then(|form| form.local_model_check.as_ref())
        .filter(|check| {
            *check.profile.id() == id
                && check.profile.master() == master
                && check.profile_revision == profile.revision
        })
    {
        let summary = if check.asked.is_some() {
            "Checking saved profile…".to_owned()
        } else if check.failed {
            "Could not check the saved profile. Try again.".to_owned()
        } else if let Some(result) = &check.result {
            if result.status == LocalModelListStatus::Listed {
                let available = result.models.iter().any(|model| model.id == profile.model);
                if available {
                    "Configured model is available".to_owned()
                } else if let [only] = result.models.as_slice() {
                    format!(
                        "Configured model is not listed. This server reports one model: {}. Edit this profile to use it.",
                        only.id
                    )
                } else {
                    "Configured model is not listed".to_owned()
                }
            } else {
                client_present::local_model_list_status(result.status)
                    .headline(client_present::Case::Sentence)
            }
        } else {
            String::new()
        };
        if !summary.is_empty() {
            body = body.push(text(summary));
        }
        if let Some(result) = check
            .result
            .as_ref()
            .filter(|r| r.status == LocalModelListStatus::Listed)
        {
            for model in &result.models {
                let context = model
                    .context_window_tokens
                    .map(|n| format!(" ({n} tokens)"))
                    .unwrap_or_default();
                body = body.push(text(format!("{}{}", model.id, context)));
            }
        }
    }
    crate::app::layers::item_gate(body.into(), format!("profile:{master}:{id}"))
}

/// A model server with what it takes and the profiles that use it.
fn server_line<'a>(
    app: &'a App,
    l: Ctx,
    owner: LayerId,
    master: MasterId,
    server: &'a ModelServerView,
    profiles: &'a [ProfileView],
) -> Element<'a, Message> {
    let open = ServerMsg::Open(owner, master, server.address.clone());
    let change = app.sink.is_some().then(|| {
        Action::new(
            "Change",
            ActionKind::Secondary,
            ActionState::Enabled(Message::ModelServer(open)),
        )
    });
    let users: Vec<_> = profiles
        .iter()
        .filter(|profile| profile.server == server.address)
        .map(|profile| client_present::profile_name(&profile.name))
        .collect();
    let row = ListRow::new(l, server.address.as_str(), change)
        .meta(client_present::model_server_settings(&server.settings))
        .badge(format!("Used by {}", users.join(", ")));
    crate::app::layers::item_gate(row.into(), format!("server:{master}:{}", server.address))
}

pub(super) fn list<'a>(app: &'a App, l: Ctx, owner: LayerId) -> Element<'a, Message> {
    let mut col = column![].spacing(l.space(Spacing::Sm));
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
        if let Some(error) = app.catalog.offers_failure.get(&master.id) {
            col = col.push(crate::ui::notice(
                l,
                crate::app::Severity::Warning,
                &client_present::Wording::label("Model profiles could not be refreshed")
                    .with_detail(error.to_string()),
                [Action::new(
                    "Try again",
                    ActionKind::Secondary,
                    ActionState::Enabled(msg(ProfilesMsg::Refresh(master.id))),
                )],
            ));
        }
        col = col.push(
            EmptyState::of(
                &remote,
                client_present::Wording::label("No model profiles yet"),
                reload,
            )
            .view(l, body),
        );
        let servers = offer
            .map(|offer| offer.servers.as_slice())
            .unwrap_or_default();
        if !servers.is_empty() {
            let rows = servers
                .iter()
                .map(|server| server_line(app, l, owner, master.id, server, profiles));
            col = col.push(section(l, "Model servers", column(rows)));
        }
    }
    col.into()
}
