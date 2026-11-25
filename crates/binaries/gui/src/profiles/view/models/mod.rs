//! The model catalogue under the model field: matches with context and
//! prices; a press uses one, `+ fallback` adds one to the fallbacks.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::ModelView;
use iced::widget::{Space, button, checkbox, column, container, row, scrollable};
use iced::{Center, Color, Element, Fill};

use crate::app::Message;
use crate::icons::Icon;
use crate::theme;
use crate::ui::{Look, MONO};
use crate::units::{per_mtok, tokens};

use super::super::{ProfileForm, ProfilesMsg};
use super::msg;

const LIST_H: f32 = 220.0;

/// `128k ctx · $3.00 / $15.00 per Mtok`.
fn model_facts(model: &ModelView) -> String {
    let mut facts = Vec::new();
    if let Some(context) = model.context_length {
        facts.push(format!("{} ctx", tokens(u64::from(context))));
    }
    facts.push(format!(
        "{} / {} per Mtok",
        per_mtok(model.pricing.prompt),
        per_mtok(model.pricing.completion)
    ));
    if let Some(date) = model.expires_on {
        facts.push(format!("retires {date}"));
    }
    facts.join(" · ")
}

fn entry<'a>(l: Look, model: &'a ModelView, picked: bool) -> Element<'a, Message> {
    let p = l.pal;
    let name = (!model.name.is_empty() && model.name != model.id)
        .then(|| l.label(model.name.as_str(), 11.5, p.muted));
    let text = column![
        row![l.mono(
            model.id.as_str(),
            12.0,
            if picked { p.accent } else { p.text }
        )]
        .push(name)
        .spacing(8)
        .align_y(Center),
        l.label(model_facts(model), 11.0, p.faint),
    ]
    .spacing(2)
    .width(Fill);
    let pick = button(text)
        .padding([4, 6])
        .style(theme::ghost(p, picked, theme::R_SM))
        .on_press(msg(ProfilesMsg::PickModel(model.id.clone())));
    let fallback = button(l.label("+ fallback", 11.0, p.muted))
        .padding([2, 6])
        .style(theme::ghost(p, false, theme::R_SM))
        .on_press(msg(ProfilesMsg::AddFallback(model.id.clone())));
    row![
        l.fx(pick, Color::TRANSPARENT, p.hover, theme::R_SM),
        fallback
    ]
    .spacing(4)
    .align_y(Center)
    .into()
}

fn status(form: &ProfileForm) -> String {
    let search = &form.search;
    if let Some(why) = &search.failed {
        return format!("Catalogue unavailable: {why}");
    }
    if search.asked.is_some() || search.due.is_some() {
        return "Searching…".to_owned();
    }
    let stale = if search.stale {
        " (catalogue may be outdated)"
    } else {
        ""
    };
    format!("{} of {} models{stale}", search.models.len(), search.total)
}

pub(super) fn list<'a>(l: Look, form: &'a ProfileForm) -> Element<'a, Message> {
    let p = l.pal;
    let search = &form.search;
    let toggle = if search.open {
        "Hide catalogue"
    } else {
        "Browse catalogue"
    };
    let mut head = row![
        button(l.label(toggle, 11.5, p.muted))
            .padding([2, 6])
            .style(theme::ghost(p, false, theme::R_SM))
            .on_press(msg(ProfilesMsg::Browse(!search.open))),
        Space::new().width(Fill),
    ]
    .spacing(8)
    .align_y(Center);
    if !search.open {
        return head.into();
    }
    head = head
        .push(
            checkbox(search.all_models)
                .label("Without tools too")
                .text_size(l.ui(11.5))
                .on_toggle(|on| msg(ProfilesMsg::AllModels(on))),
        )
        .push(l.icon_btn(Icon::Refresh, 12.0, false, msg(ProfilesMsg::RefreshModels)));
    let picked = form.model.trim();
    let mut rows = column![].spacing(2);
    for model in &search.models {
        rows = rows.push(entry(l, model, model.id == picked));
    }
    if search.next.is_some() {
        rows = rows.push(
            button(l.label("More", 11.5, p.muted))
                .padding([2, 8])
                .style(theme::outline(p))
                .on_press_maybe(search.asked.is_none().then(|| msg(ProfilesMsg::MoreModels))),
        );
    }
    let body = container(scrollable(rows).style(theme::scrollbar(p))).max_height(LIST_H);
    column![head, l.label(status(form), 11.0, p.faint), body]
        .spacing(4)
        .into()
}
