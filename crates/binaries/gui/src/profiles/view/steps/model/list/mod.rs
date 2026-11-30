//! The searchable model catalogue, shared by the model and fallback pickers.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{ModelParam, ModelView};
use iced::widget::{Space, button, checkbox, column, container, row, scrollable};
use iced::{Center, Color, Element, Fill};

use crate::app::Message;
use crate::icons::Icon;
use crate::theme;
use crate::ui::Look;
use crate::units::{per_mtok, tokens};
use crate::wizard::field;

use super::super::super::super::{ProfileForm, ProfilesMsg};
use super::super::super::{input, msg, small};

const LIST_H: f32 = 230.0;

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
    l: Look,
    model: &'a ModelView,
    marked: bool,
    pick: fn(String) -> ProfilesMsg,
    verb: &'a str,
) -> Element<'a, Message> {
    let p = l.pal;
    let name = (!model.name.is_empty() && model.name != model.id)
        .then(|| l.label(model.name.as_str(), 12.0, p.muted));
    let text = column![
        row![l.mono(
            model.id.as_str(),
            12.0,
            if marked { p.accent } else { p.text }
        )]
        .push(name)
        .spacing(8)
        .align_y(Center),
        l.label(model_facts(model), 11.0, p.faint),
    ]
    .spacing(2)
    .width(Fill);
    let body = row![text, l.label(verb, 11.5, p.accent)]
        .spacing(8)
        .align_y(Center);
    let pick = button(body)
        .padding([5, 8])
        .width(Fill)
        .style(theme::ghost(p, marked, theme::R_SM))
        .on_press(msg(pick(model.id.clone())));
    l.fx(pick, Color::TRANSPARENT, p.hover, theme::R_SM)
}

fn status<'a>(l: Look, form: &'a ProfileForm, query: &str) -> Element<'a, Message> {
    let p = l.pal;
    let search = &form.search;
    if let Some(why) = &search.failed {
        return row![
            l.label(
                format!("The catalogue could not be loaded. {why}"),
                12.0,
                p.red
            )
            .width(Fill),
            small(l, "Try again", Some(ProfilesMsg::RefreshModels)),
        ]
        .spacing(8)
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
    l: Look,
    form: &'a ProfileForm,
    query: &'a str,
    on_query: fn(String) -> ProfilesMsg,
    pick: fn(String) -> ProfilesMsg,
    verb: &'a str,
    marked: &[&str],
) -> Element<'a, Message> {
    let p = l.pal;
    let search = &form.search;
    let mut rows = column![].spacing(2);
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
    let tools = checkbox(search.all_models)
        .label("Also show models that cannot use tools")
        .text_size(l.ui(11.5))
        .on_toggle(|on| msg(ProfilesMsg::AllModels(on)));
    let results = container(scrollable(rows).style(theme::scrollbar(p))).max_height(LIST_H);
    column![
        field(
            l,
            "Search models",
            Some("Tau works best with models that can use tools."),
            None,
            input(l, "for example claude, gpt or llama", query, on_query),
        ),
        status(l, form, query),
        results,
        row![tools, Space::new().width(Fill)].align_y(Center),
    ]
    .spacing(6)
    .into()
}
