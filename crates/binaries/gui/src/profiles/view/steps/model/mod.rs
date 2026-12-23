//! Step 3: the model, from the catalogue or typed, and its token limits.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use client_present::Case;
use client_state::view::{LocalModelListStatus, ModelParam, ModelView};
use iced::widget::{Space, button, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::icons::Icon;
use crate::theme;
use crate::ui::{Ctx, MONO};
use crate::units::{per_mtok, tokens};
use crate::wizard::field;

use super::super::super::{Field, ParamsDraft, Picker, ProfileForm, ProfilesMsg, Step};
use super::super::page::shown;
use super::super::{input, msg, small};
use super::{disclosure, intro, stack};

pub(super) use list::model_facts;

pub(super) mod list;

pub(super) fn body<'a>(app: &'a App, l: Ctx, form: &'a ProfileForm) -> Element<'a, Message> {
    let p = l.pal;
    let mut items = Vec::new();
    let model_error = shown(app, form, Step::Model, Field::Model);
    if form.is_openrouter() {
        items.push(intro(
            l,
            "Pick the model that answers your requests. Search by name or maker.",
        ));
        items.push(list::catalogue(
            l,
            form,
            Picker::Primary,
            ProfilesMsg::PickModel,
            "Use",
            &[form.model.trim()],
        ));
        if let Some(picked) = form.picked_model() {
            let text = format!("Selected: {} ({})", picked.id, model_facts(picked));
            items.push(l.label(text, Type::Small, p.muted).into());
        }
        items.push(disclosure(
            l,
            "Use a model id that is not listed",
            form.manual,
            ProfilesMsg::Manual(!form.manual),
        ));
        if form.manual || !form.model.trim().is_empty() && form.picked_model().is_none() {
            items.push(field(
                l,
                "Model id",
                Some("The exact id from the provider, for example anthropic/claude-sonnet-4."),
                model_error,
                input(l, "Type a model id", &form.model, ProfilesMsg::Model).id("profile-model"),
            ));
        } else if let Some(why) = model_error {
            items.push(l.label(why, Type::Small, p.red).into());
        }
    } else {
        items.push(intro(l, "Which model should this server run?"));
        if form.local_server
            && let Some(result) = &form.local_probe_result
            && result.status == LocalModelListStatus::Listed
        {
            let rows = result.models.iter().map(|model| {
                let context = model
                    .context_window_tokens
                    .map(|count| format!(" ({} tokens)", tokens(count.into())))
                    .unwrap_or_default();
                crate::ui::Action::new(
                    format!("{}{}", model.id, context),
                    crate::ui::ActionKind::Secondary,
                    crate::ui::ActionState::Enabled(msg(ProfilesMsg::LocalModel(model.clone()))),
                )
                .selected(form.model == model.id)
                .view(l)
            });
            items.push(field(
                l,
                "Models found",
                Some("Choose a model id reported by this server."),
                None,
                column(rows).spacing(l.space(Spacing::Sm)),
            ));
            if form.reported_context.is_some() {
                items.push(super::toggle(
                    l,
                    "Use the server-reported context size",
                    form.use_reported_context,
                    ProfilesMsg::UseReportedContext,
                ));
            }
        }
        items.push(field(
            l,
            "Model id",
            Some("The model name your server expects."),
            model_error,
            input(l, "Type a model id", &form.model, ProfilesMsg::Model).id("profile-model"),
        ));
    }
    items.push(limits(app, l, form));
    stack(l, items)
}

/// Explains the context window and, once it has a size, says where that came from.
fn window_help(params: &ParamsDraft) -> String {
    let help = "How much text the model can read at once, in tokens.";
    if params.context_window.trim().is_empty() {
        return help.to_owned();
    }
    let source = client_present::window_source(params.window_source).headline(Case::Sentence);
    format!("{help} {source}.")
}

fn limits<'a>(app: &'a App, l: Ctx, form: &'a ProfileForm) -> Element<'a, Message> {
    let p = l.pal;
    let head = disclosure(
        l,
        "Token limits (optional)",
        form.limits_open,
        ProfilesMsg::Limits(!form.limits_open),
    );
    if !form.limits_open {
        return head;
    }
    let source = if form.limits_from_catalogue {
        "Filled in from the catalogue. Change them only if you need to."
    } else {
        "Leave empty to use the provider's own limits."
    };
    let error = shown(app, form, Step::Model, Field::Limits);
    let d = &form.params;
    let fields = row![
        field(
            l,
            "Context window",
            Some(window_help(d)),
            None,
            input(l, "tokens", &d.context_window, |s| {
                ProfilesMsg::Params(crate::profiles::ParamsMsg::ContextWindow(s))
            }),
        ),
        field(
            l,
            "Longest answer",
            Some("The most the model may write in one reply, in tokens."),
            None,
            input(l, "tokens", &d.max_output, |s| {
                ProfilesMsg::Params(crate::profiles::ParamsMsg::MaxOutput(s))
            }),
        ),
    ]
    .spacing(l.space(Spacing::Md));
    let mut col = column![head, l.label(source, Type::Caption, p.muted), fields]
        .spacing(l.space(Spacing::Md));
    if let Some(why) = error {
        col = col.push(l.label(why, Type::Small, p.red));
    }
    col.into()
}
