//! Step 5 (OpenRouter, optional): provider preference, fallbacks, advanced limits.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use client_state::view::SortBy;
use iced::widget::{Space, column, row};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::theme;
use crate::ui::Ctx;
use crate::wizard::{choice_card, field};

use super::super::super::{
    Field, PartitionChoice, Picker, ProfileForm, ProfilesMsg, RoutingMsg, SortChoice, Step, Tri,
};
use super::super::page::shown;
use super::super::{input, msg};
use super::model::list::catalogue;
use super::{disclosure, intro, stack, toggle};

fn rm(m: RoutingMsg) -> Message {
    msg(ProfilesMsg::Routing(m))
}

fn text<'a>(
    l: Ctx,
    label: &'a str,
    help: &'a str,
    value: &'a str,
    on: fn(String) -> RoutingMsg,
) -> Element<'a, Message> {
    field(
        l,
        label,
        Some(help),
        None,
        input(l, "", value, move |s| ProfilesMsg::Routing(on(s))),
    )
}

fn tri<'a>(
    l: Ctx,
    label: &'a str,
    help: &'a str,
    value: Tri,
    on: fn(Tri) -> RoutingMsg,
) -> Element<'a, Message> {
    field(
        l,
        label,
        Some(help),
        None,
        crate::ui::select(
            l,
            label,
            Tri::ALL,
            Some(&value),
            ToString::to_string,
            move |t| rm(on(t)),
            client_present::Wording::label("No choices are available"),
        ),
    )
}

pub(super) fn body<'a>(app: &'a App, l: Ctx, form: &'a ProfileForm) -> Element<'a, Message> {
    let p = l.pal;
    let d = &form.routing;
    let mut items = vec![intro(
        l,
        "Optional. The defaults work for most people, so you can simply continue.",
    )];
    let sorts: [(SortChoice, &str, &str); 4] = [
        (
            SortChoice(None),
            "Let OpenRouter choose",
            "A balance of price and speed. Recommended.",
        ),
        (
            SortChoice(Some(SortBy::Price)),
            "Cheapest first",
            "Prefer the provider with the lowest price.",
        ),
        (
            SortChoice(Some(SortBy::Throughput)),
            "Fastest writing first",
            "Prefer the provider that writes the most per second.",
        ),
        (
            SortChoice(Some(SortBy::Latency)),
            "Quickest to start first",
            "Prefer the provider that begins answering soonest.",
        ),
    ];
    let mut cards = column![].spacing(l.space(Spacing::Md));
    for (choice, title, detail) in sorts {
        cards = cards.push(choice_card(
            l,
            title,
            detail,
            d.sort == choice,
            rm(RoutingMsg::Sort(choice)),
        ));
    }
    items.push(field(
        l,
        "How should OpenRouter pick a provider for the model?",
        None::<&str>,
        None,
        cards,
    ));
    items.push(toggle(
        l,
        "Only use providers that do not store or train on my prompts",
        d.data_collection == Tri::Deny,
        |on| {
            ProfilesMsg::Routing(RoutingMsg::DataCollection(if on {
                Tri::Deny
            } else {
                Tri::Default
            }))
        },
    ));
    items.push(fallbacks(l, form));
    items.push(disclosure(
        l,
        "Advanced routing",
        form.advanced,
        ProfilesMsg::Advanced(!form.advanced),
    ));
    if form.advanced {
        items.push(advanced(l, form));
    }
    if let Some(why) = shown(app, form, Step::Routing, Field::Routing) {
        items.push(l.label(why, Type::Small, p.red).into());
    }
    stack(l, items)
}

fn fallbacks<'a>(l: Ctx, form: &'a ProfileForm) -> Element<'a, Message> {
    let p = l.pal;
    let listed = form.routing.fallback_models();
    let mut chips = column![].spacing(l.space(Spacing::Sm));
    for id in &listed {
        chips = chips.push(crate::ui::ActionBar::new(
            l,
            crate::ui::Line::new(l, id.clone()),
            [crate::ui::Action::new(
                "Remove",
                crate::ui::ActionKind::Secondary,
                crate::ui::ActionState::Enabled(msg(ProfilesMsg::RemoveFallback(id.clone()))),
            )],
        ));
    }
    let state = if listed.is_empty() {
        l.label("No fallback models yet.", Type::Small, p.faint)
    } else {
        l.label("In this order:", Type::Small, p.muted)
    };
    let marked: Vec<&str> = listed.iter().map(String::as_str).collect();
    let picker = catalogue(
        l,
        form,
        Picker::Fallback,
        ProfilesMsg::AddFallback,
        "Add",
        &marked,
    );
    field(
        l,
        "Fallback models",
        Some("If your main model is unavailable, OpenRouter tries these in order."),
        None,
        column![state, chips, picker].spacing(l.space(Spacing::Md)),
    )
}

fn advanced<'a>(l: Ctx, form: &'a ProfileForm) -> Element<'a, Message> {
    let d = &form.routing;
    let mut col = column![
        text(
            l,
            "Preferred providers, in order",
            "Short provider names such as deepinfra, separated by commas.",
            &d.order,
            RoutingMsg::Order
        ),
        text(
            l,
            "Only these providers",
            "Leave empty to allow any. Separate names with commas.",
            &d.only,
            RoutingMsg::Only
        ),
        text(
            l,
            "Never these providers",
            "Providers to avoid. Separate names with commas.",
            &d.ignore,
            RoutingMsg::Ignore
        ),
        tri(
            l,
            "Try other providers if those fail",
            "Default lets OpenRouter try others; deny stops after the preferred ones.",
            d.allow_fallbacks,
            RoutingMsg::AllowFallbacks
        ),
        tri(
            l,
            "Providers that may collect data",
            "Allow or deny providers that keep your prompts.",
            d.data_collection,
            RoutingMsg::DataCollection
        ),
        toggle(
            l,
            "Require providers to support every setting I use",
            d.require_parameters,
            |on| ProfilesMsg::Routing(RoutingMsg::RequireParameters(on)),
        ),
        toggle(l, "Zero data retention only", d.zdr, |on| {
            ProfilesMsg::Routing(RoutingMsg::Zdr(on))
        },),
        text(
            l,
            "Model precision",
            "For example fp8 or bf16. Lower precision is cheaper and faster, slightly less exact.",
            &d.quantizations,
            RoutingMsg::Quantizations
        ),
    ]
    .spacing(l.space(Spacing::Md));
    if d.sort.0.is_some() {
        col = col.push(field(
            l,
            "Ordering applies",
            Some("Sort within the model's providers, or across all of them."),
            None,
            crate::ui::select(
                l,
                "Ordering applies",
                PartitionChoice::ALL,
                Some(&d.partition),
                ToString::to_string,
                |c| rm(RoutingMsg::Partition(c)),
                client_present::Wording::label("No ordering options are available"),
            ),
        ));
    }
    col.push(text(
        l,
        "Highest prompt price",
        "Dollars per million tokens sent. Leave empty for no limit.",
        &d.max_prompt,
        RoutingMsg::MaxPrompt,
    ))
    .push(text(
        l,
        "Highest answer price",
        "Dollars per million tokens written. Leave empty for no limit.",
        &d.max_completion,
        RoutingMsg::MaxCompletion,
    ))
    .push(text(
        l,
        "Lowest speed",
        "Tokens per second the provider must reach.",
        &d.min_throughput,
        RoutingMsg::MinThroughput,
    ))
    .push(text(
        l,
        "Longest delay before answering",
        "Milliseconds the provider may take to start.",
        &d.max_latency,
        RoutingMsg::MaxLatency,
    ))
    .into()
}
