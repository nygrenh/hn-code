//! The searchable model catalogue, shared by the model and fallback pickers.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use client_state::view::{ModelParam, ModelView};
use iced::widget::{Space, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::icons::Icon;
use crate::ui::Ctx;
use crate::units::{per_mtok, tokens};
use crate::wizard::field;

use super::super::super::super::{ProfileForm, ProfilesMsg};
use super::super::super::{input, msg, small};

/// `200k ctx · $3.00 / $15.00 per Mtok · tools · reasoning`.
pub(in super::super) fn model_facts(model: &ModelView) -> String {
    let mut facts = Vec::new();
    if let Some(context) = model.context_length {
        facts.push(format!("{} context", tokens(u64::from(context))));
    }
    facts.push(format!(
        "{} in / {} out per million tokens",
        per_mtok(model.pricing.prompt),
        per_mtok(model.pricing.completion)
    ));
    facts.push(
        if model.supports(ModelParam::Tools) {
            "works with tools"
        } else {
            "no tool support"
        }
        .to_owned(),
    );
    if model.reasoning.is_some() || model.supports(ModelParam::Reasoning) {
        facts.push("can reason".to_owned());
    }
    if let Some(date) = model.expires_on {
        facts.push(format!("retires {date}"));
    }
    facts.join(" · ")
}

fn entry<'a>(
    l: Ctx,
    model: &'a ModelView,
    marked: bool,
    pick: fn(String) -> ProfilesMsg,
    verb: &'a str,
) -> Element<'a, Message> {
    let title = if model.name.is_empty() || model.name == model.id {
        model.id.clone()
    } else {
        format!("{} · {}", model.name, model.id)
    };
    let choose = crate::ui::Action::new(
        verb,
        crate::ui::ActionKind::Secondary,
        crate::ui::ActionState::Enabled(msg(pick(model.id.clone()))),
    )
    .id(format!("pick-model:{}", model.id))
    .selected(marked);
    crate::ui::ListRow::new(l, title, [choose])
        .meta(model_facts(model))
        .into()
}

fn status<'a>(l: Ctx, form: &'a ProfileForm, query: &str) -> Element<'a, Message> {
    let p = l.pal;
    let search = &form.search;
    if let Some(why) = &search.failed {
        return row![
            l.label(
                format!(
                    "The catalogue could not be loaded. {}",
                    crate::errors::human_failure(why)
                ),
                12.0,
                p.red
            )
            .width(Fill),
            small(l, "Try again", Some(ProfilesMsg::RefreshModels)),
        ]
        .spacing(Spacing::Md.pixels())
        .align_y(Center)
        .into();
    }
    if search.loading() && search.models.is_empty() {
        return l.label("Loading the catalogue…", 12.0, p.amber).into();
    }
    if search.models.is_empty() {
        let text = if query.trim().is_empty() {
            "The catalogue is empty.".to_owned()
        } else {
            "No models match. Try a shorter search.".to_owned()
        };
        return l.label(text, 12.0, p.muted).into();
    }
    let stale = if search.stale {
        " (the catalogue may be out of date)"
    } else {
        ""
    };
    let text = format!(
        "Showing {} of {} models{stale}",
        search.models.len(),
        search.total
    );
    l.label(text, 11.5, p.faint).into()
}

/// The search field and its results. `pick` builds the message of a press,
/// `verb` names it, `marked` holds the ids to highlight.
pub(in super::super) fn catalogue<'a>(
    l: Ctx,
    form: &'a ProfileForm,
    query: &'a str,
    on_query: fn(String) -> ProfilesMsg,
    pick: fn(String) -> ProfilesMsg,
    verb: &'a str,
    marked: &[&str],
) -> Element<'a, Message> {
    let search = &form.search;
    let mut rows = column![].spacing(Spacing::Xs.pixels());
    for model in &search.models {
        rows = rows.push(entry(
            l,
            model,
            marked.contains(&model.id.as_str()),
            pick,
            verb,
        ));
    }
    if search.next.is_some() {
        rows = rows.push(small(
            l,
            "Show more",
            search.asked.is_none().then_some(ProfilesMsg::MoreModels),
        ));
    }
    let tools = crate::ui::switch(
        l,
        "Also show models that cannot use tools",
        search.all_models,
        crate::ui::SwitchState::Enabled(Box::new(|on| msg(ProfilesMsg::AllModels(on)))),
    );
    let results = container(rows);
    column![
        field(
            l,
            "Search models",
            Some("hn-code works best with models that can use tools."),
            None,
            input(l, "for example claude, gpt or llama", query, on_query),
        ),
        status(l, form, query),
        results,
        row![tools, Space::new().width(Fill)].align_y(Center),
    ]
    .spacing(Spacing::Sm.pixels())
    .into()
}
