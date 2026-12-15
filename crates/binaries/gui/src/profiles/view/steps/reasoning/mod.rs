//! Step 4: how much the model thinks before it answers.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use client_state::view::{ReasoningBudgetSupport, ReasoningLevel, ReasoningRequirement};
use iced::Element;
use iced::widget::{column, row};

use crate::app::{App, Message};
use crate::profiles::params::efforts;
use crate::theme;
use crate::ui::Ctx;
use crate::wizard::{choice_card, field};

use super::super::super::{Field, ParamsMsg, ProfileForm, ProfilesMsg, ReasoningMode, Step};
use super::super::page::shown;
use super::super::{input, msg};
use super::{intro, stack, toggle};

fn mode(mode: ReasoningMode) -> Message {
    msg(ProfilesMsg::Params(ParamsMsg::Mode(mode)))
}

pub(super) fn body<'a>(app: &'a App, l: Ctx, form: &'a ProfileForm) -> Element<'a, Message> {
    let p = l.pal;
    let d = &form.params;
    let support = form.picked_model().and_then(|m| m.reasoning.as_ref());
    let mandatory = support.is_some_and(|s| s.mandatory == ReasoningRequirement::Mandatory);
    let budget_ok = form.is_openrouter()
        && support.is_none_or(|s| s.budget != ReasoningBudgetSupport::Unsupported);
    let mut items = vec![intro(
        l,
        "Some models think before they answer. More thinking is slower and costs more, but can help on hard tasks.",
    )];
    if form.picked_model().is_none() {
        items.push(
            l.label(
                "hn-code cannot tell whether this model can think. If unsure, keep the default.",
                Type::Small,
                p.amber,
            )
            .into(),
        );
    }
    let on = |m: ReasoningMode| d.mode == m;
    items.push(choice_card(
        l,
        "Let the provider decide",
        "Use the model's own default. A good choice when you are not sure.",
        on(ReasoningMode::Default),
        mode(ReasoningMode::Default),
    ));
    if !mandatory {
        items.push(choice_card(
            l,
            "Do not think",
            "Answers come right away. Fastest and cheapest.",
            on(ReasoningMode::Off),
            mode(ReasoningMode::Off),
        ));
    }
    items.push(choice_card(
        l,
        "Think a set amount",
        "Choose how hard the model thinks, from a little to a lot.",
        on(ReasoningMode::Effort),
        mode(ReasoningMode::Effort),
    ));
    if d.mode == ReasoningMode::Effort {
        items.push(effort_row(l, form));
    }
    if budget_ok {
        items.push(choice_card(
            l,
            "Limit the thinking",
            "Cap how many tokens the model may spend thinking.",
            on(ReasoningMode::Budget),
            mode(ReasoningMode::Budget),
        ));
        if d.mode == ReasoningMode::Budget {
            let error = shown(app, form, Step::Reasoning, Field::Reasoning);
            items.push(field(
                l,
                "Thinking budget",
                Some("The most tokens it may use to think, for example 4000."),
                error,
                input(l, "tokens", &d.budget, |s| {
                    ProfilesMsg::Params(ParamsMsg::Budget(s))
                }),
            ));
        }
    }
    if form.is_openrouter() {
        items.push(toggle(
            l,
            "Hide the thinking text (the model still thinks, but you do not see it)",
            d.hidden,
            |on| ProfilesMsg::Params(ParamsMsg::Hidden(on)),
        ));
    }
    if d.mode != ReasoningMode::Budget
        && let Some(why) = shown(app, form, Step::Reasoning, Field::Reasoning)
    {
        items.push(l.label(why, Type::Small, p.red).into());
    }
    stack(l, items)
}

fn effort_row<'a>(l: Ctx, form: &'a ProfileForm) -> Element<'a, Message> {
    let p = l.pal;
    let offered = form
        .picked_model()
        .and_then(|m| m.reasoning.as_ref())
        .map(|s| s.efforts.clone())
        .filter(|e| !e.is_empty());
    let mut line = row![].spacing(l.space(Spacing::Sm));
    for level in efforts() {
        if offered.as_ref().is_some_and(|e| !e.contains(&level)) {
            continue;
        }
        let selected = form.params.effort == level;
        line = line.push(
            crate::ui::Action::new(
                client_present::reasoning_level(level).headline.into_owned(),
                crate::ui::ActionKind::Secondary,
                crate::ui::ActionState::Enabled(msg(ProfilesMsg::Params(ParamsMsg::Effort(level)))),
            )
            .selected(selected)
            .view(l),
        );
    }
    column![
        line,
        l.label(
            "Minimal and low think briefly; high and above think at length.",
            Type::Caption,
            p.faint
        ),
    ]
    .spacing(l.space(Spacing::Sm))
    .into()
}
