//! The last step: everything chosen, each section editable.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Case;
use client_state::view::SortBy;
use iced::Element;
use iced::widget::column;

use crate::app::{App, Message};
use crate::profiles::kind;
use crate::ui::Ctx;
use crate::wizard::{Nav, review_section};

use super::super::super::{ProfileForm, ProfilesMsg, ReasoningMode, Step};
use super::super::msg;
use super::{intro, stack};

fn section<'a>(
    l: Ctx,
    form: &'a ProfileForm,
    step: Step,
    lines: &[(&'a str, String)],
) -> Option<Element<'a, Message>> {
    let index = form.steps.iter().position(|s| *s == step)?;
    Some(review_section(
        l,
        step.title(),
        lines,
        msg(ProfilesMsg::Nav(Nav::Edit(index))),
    ))
}

/// `text` with its first letter capitalised.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

fn or(text: &str, empty: &str) -> String {
    if text.trim().is_empty() {
        empty.to_owned()
    } else {
        text.trim().to_owned()
    }
}

fn connection_lines<'a>(form: &ProfileForm, key: String) -> Vec<(&'a str, String)> {
    let mut lines = vec![("API key", key)];
    if !form.base_url.trim().is_empty() {
        lines.push(("Server address", form.base_url.trim().to_owned()));
    }
    lines
}

/// The model's lines; a size nobody set or reported is left out, not shown as unset.
fn model_lines<'a>(
    form: &ProfileForm,
    params: &crate::profiles::ParamsDraft,
    from: &str,
) -> Vec<(&'a str, String)> {
    let mut lines = vec![("Model", form.model.trim().to_owned())];
    let context = params.context_window.trim();
    if !context.is_empty() {
        let source = client_present::window_source(params.window_source).headline(Case::Lower);
        lines.push(("Context window", format!("{context} ({source})")));
    }
    let output = params.max_output.trim();
    if !output.is_empty() {
        lines.push(("Longest answer", format!("{output}{from}")));
    }
    lines
}

pub(super) fn body<'a>(app: &'a App, l: Ctx, form: &'a ProfileForm) -> Element<'a, Message> {
    let master = form.target(&app.model);
    let offers = master.and_then(|m| app.catalog.offers.get(&m));
    let provider = form
        .kind
        .map(|k| kind::label(offers, k))
        .unwrap_or_default();
    let key = if form.editing.is_some() && !form.replace_key {
        "Unchanged".to_owned()
    } else if form.secret.is_blank() {
        "None stored".to_owned()
    } else {
        "Stored securely on the master".to_owned()
    };
    let params = form.effective_params();
    let from = if form.limits_from_catalogue {
        " (from the catalogue)"
    } else {
        ""
    };
    let mut items = vec![intro(l, "Check everything, then create the profile.")];
    let sections = [
        section(
            l,
            form,
            Step::Provider,
            &[
                ("Provider", provider.clone()),
                ("Master", sentence(&app.profile_master_label(master))),
            ],
        ),
        section(l, form, Step::Connection, &connection_lines(form, key)),
        section(l, form, Step::Model, &model_lines(form, &params, from)),
        section(
            l,
            form,
            Step::Reasoning,
            &[("Thinking", reasoning(&params))],
        ),
        section(
            l,
            form,
            Step::Routing,
            &[
                ("Provider choice", routing(form)),
                (
                    "Fallbacks",
                    or(&form.routing.fallback_models().join(", "), "None"),
                ),
            ],
        ),
        section(
            l,
            form,
            Step::Name,
            &[("Name", form.name.trim().to_owned())],
        ),
    ];
    items.extend(sections.into_iter().flatten());
    if let Some(note) = &form.note {
        items.push(crate::ui::notice(
            l,
            crate::app::Severity::Warning,
            &note.wording(),
            [],
        ));
    }
    stack(l, items)
}

fn reasoning(params: &crate::profiles::ParamsDraft) -> String {
    let mut text = match params.mode {
        ReasoningMode::Default => "Provider decides".to_owned(),
        ReasoningMode::Off => "Does not think".to_owned(),
        ReasoningMode::Effort => format!(
            "Thinks at {} effort",
            client_present::reasoning_level(params.effort).headline(client_present::Case::Lower)
        ),
        ReasoningMode::Budget => format!("Up to {} tokens", params.budget.trim()),
    };
    if params.hidden {
        text.push_str(", thinking text hidden");
    }
    text
}

fn routing(form: &ProfileForm) -> String {
    let d = &form.routing;
    let mut text = match d.sort.0 {
        None => "OpenRouter chooses".to_owned(),
        Some(SortBy::Price) => "Cheapest first".to_owned(),
        Some(SortBy::Throughput) => "Fastest writing first".to_owned(),
        Some(SortBy::Latency) => "Quickest to start first".to_owned(),
        Some(_) => "A custom order".to_owned(),
    };
    if d.data_collection == crate::profiles::Tri::Deny {
        text.push_str(", no data collection");
    }
    if d.has_advanced() {
        text.push_str(", plus advanced settings");
    }
    text
}
