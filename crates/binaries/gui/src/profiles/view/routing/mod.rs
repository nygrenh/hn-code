//! The expandable OpenRouter routing section.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{button, checkbox, column, pick_list, row};
use iced::{Center, Color, Element, Fill};

use crate::anim::chevron;
use crate::app::Message;
use crate::theme;
use crate::ui::Look;

use super::super::{PartitionChoice, ProfileForm, ProfilesMsg, RoutingMsg, SortChoice, Tri};
use super::form::{caption, input};
use super::msg;

fn rm(m: RoutingMsg) -> Message {
    msg(ProfilesMsg::Routing(m))
}

fn field<'a>(
    l: Look,
    hint: &'a str,
    value: &'a str,
    on: fn(String) -> RoutingMsg,
) -> Element<'a, Message> {
    input(l, hint, value, move |s| ProfilesMsg::Routing(on(s)))
}

fn tri<'a>(l: Look, label: &'a str, value: Tri, on: fn(Tri) -> RoutingMsg) -> Element<'a, Message> {
    row![
        l.label(label, 12.5, l.pal.muted).width(Fill),
        pick_list(Tri::ALL, Some(value), move |t| rm(on(t))).text_size(l.ui(12.5)),
    ]
    .spacing(8)
    .align_y(Center)
    .into()
}

fn toggle<'a>(
    l: Look,
    label: &'a str,
    on: bool,
    msg: fn(bool) -> RoutingMsg,
) -> Element<'a, Message> {
    checkbox(on)
        .label(label)
        .text_size(l.ui(12.5))
        .on_toggle(move |v| rm(msg(v)))
        .into()
}

fn body<'a>(l: Look, form: &'a ProfileForm) -> Element<'a, Message> {
    let d = &form.routing;
    let sort = row![
        pick_list(SortChoice::ALL, Some(d.sort), |s| rm(RoutingMsg::Sort(s)))
            .text_size(l.ui(12.5))
            .width(Fill),
    ]
    .push(d.sort.0.is_some().then(|| {
        pick_list(PartitionChoice::ALL, Some(d.partition), |c| {
            rm(RoutingMsg::Partition(c))
        })
        .text_size(l.ui(12.5))
        .width(Fill)
    }))
    .spacing(8);
    let prices = row![
        field(l, "Max prompt $/Mtok", &d.max_prompt, RoutingMsg::MaxPrompt),
        field(
            l,
            "Max completion $/Mtok",
            &d.max_completion,
            RoutingMsg::MaxCompletion
        ),
    ]
    .spacing(8);
    let performance = row![
        field(
            l,
            "Min throughput (tok/s)",
            &d.min_throughput,
            RoutingMsg::MinThroughput
        ),
        field(
            l,
            "Max latency (ms)",
            &d.max_latency,
            RoutingMsg::MaxLatency
        ),
    ]
    .spacing(8);
    column![
        caption(l, "MODEL FALLBACKS"),
        field(
            l,
            "Fallback model ids, comma-separated",
            &d.fallbacks,
            RoutingMsg::Fallbacks
        ),
        caption(l, "PROVIDERS"),
        field(
            l,
            "Preferred order (provider slugs)",
            &d.order,
            RoutingMsg::Order
        ),
        field(l, "Only these providers", &d.only, RoutingMsg::Only),
        field(l, "Never these providers", &d.ignore, RoutingMsg::Ignore),
        tri(
            l,
            "Fall back to other providers",
            d.allow_fallbacks,
            RoutingMsg::AllowFallbacks
        ),
        tri(
            l,
            "Providers that collect data",
            d.data_collection,
            RoutingMsg::DataCollection
        ),
        toggle(
            l,
            "Require support for every parameter",
            d.require_parameters,
            RoutingMsg::RequireParameters
        ),
        toggle(l, "Zero data retention only", d.zdr, RoutingMsg::Zdr),
        field(
            l,
            "Quantizations, e.g. fp8, bf16",
            &d.quantizations,
            RoutingMsg::Quantizations
        ),
        sort,
        prices,
        performance,
    ]
    .spacing(8)
    .into()
}

pub(super) fn section<'a>(l: Look, form: &'a ProfileForm) -> Element<'a, Message> {
    let p = l.pal;
    let open = form.routing_open;
    let head = button(
        row![
            chevron(13.0, p.faint, open, l.reduce),
            caption(l, "ROUTING")
        ]
        .spacing(6)
        .align_y(Center),
    )
    .padding([3, 4])
    .style(theme::ghost(p, false, theme::R_SM))
    .on_press(msg(ProfilesMsg::RoutingOpen(!open)));
    let mut col = column![l.fx(head, Color::TRANSPARENT, p.hover, theme::R_SM)].spacing(8);
    if open {
        col = col.push(body(l, form));
    }
    col.into()
}
