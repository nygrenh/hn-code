//! The permissions and title pages.
use crate::prelude::*;

use client_state::view::Mode;
use iced::widget::{Space, button, column, row, text_input};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::theme;
use crate::ui::Look;
use crate::wizard::{choice_card, field, outline};

use super::super::{
    EFFECTS, Kind, Preset, RuleKind, Wait, Wizard, WizardMsg, describe, effect_label,
};
use super::{input, m};

pub(super) fn title<'a>(l: Look, w: &'a Wizard) -> Element<'a, Message> {
    let error =
        (w.title.trim().chars().count() > 120).then(|| "A title is at most 120 characters".into());
    field(
        l,
        "Session title (optional)",
        Some("Leave it empty and Tau names the session after your first message."),
        error,
        input(l, "e.g. Fix the login bug", &w.title, WizardMsg::Title),
    )
}

pub(super) fn permissions<'a>(_app: &'a App, l: Look, w: &'a Wizard) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![].spacing(16);
    if w.mode != Mode::Agent {
        col = col.push(l.label(
            "In this mode Tau cannot change anything, so these only matter if you switch to Agent later.",
            12.5,
            p.muted,
        ));
    }
    let mut presets = column![].spacing(6);
    for (preset, title, detail) in [
        (
            Preset::Ask,
            "Ask me first",
            "Tau asks before it reads, edits or runs anything that needs permission.",
        ),
        (
            Preset::Reads,
            "Let it read without asking",
            "Tau may read project files freely. Anything else still needs your answer.",
        ),
        (
            Preset::Edits,
            "Let it read and edit without asking",
            "Tau may read and edit project files freely. Running commands still needs your answer.",
        ),
        (
            Preset::Custom,
            "Choose my own rules",
            "Allow exactly the actions you list below.",
        ),
    ] {
        presets = presets.push(choice_card(
            l,
            title,
            detail,
            w.preset == preset,
            m(WizardMsg::Preset(preset)),
        ));
    }
    col = col.push(field(
        l,
        "What may Tau do without asking?",
        Some("Rules apply to this session only."),
        None,
        presets,
    ));
    if w.preset == Preset::Custom {
        col = col.push(rules(l, w));
    }
    col.push(wait(l, w)).into()
}

fn rules<'a>(l: Look, w: &'a Wizard) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![].spacing(8);
    for (index, rule) in w.rules.iter().enumerate() {
        col = col.push(
            row![
                l.label(describe(rule), 12.5, p.text),
                Space::new().width(Fill),
                outline(l, "Remove", m(WizardMsg::RuleRemove(index))),
            ]
            .align_y(Center),
        );
    }
    let mut effects = row![].spacing(6);
    for effect in EFFECTS {
        effects = effects.push(choice_button(
            l,
            effect_label(effect),
            w.rule.effect == effect,
            WizardMsg::RuleEffect(effect),
        ));
    }
    let mut kinds = row![].spacing(6);
    for kind in RuleKind::ALL {
        kinds = kinds.push(choice_button(
            l,
            kind.label(),
            w.rule.kind == kind,
            WizardMsg::RuleKind(kind),
        ));
    }
    col = col.push(field(
        l,
        "Tool",
        Some("A tool name, or * for any tool."),
        None,
        input(l, "*", &w.rule.tool, WizardMsg::RuleTool),
    ));
    col = col.push(field(
        l,
        "What it may do",
        None::<&str>,
        None,
        effects.wrap(),
    ));
    col = col.push(field(l, "When", None::<&str>, None, kinds.wrap()));
    if w.rule.kind != RuleKind::Any {
        let hint = if w.rule.kind == RuleKind::Command {
            "cargo test"
        } else {
            "src/**"
        };
        col = col.push(input(l, hint, &w.rule.text, WizardMsg::RuleText));
    }
    if let Some(error) = &w.rule_error {
        col = col.push(l.label(error.as_str(), 12.0, p.red));
    }
    col = col.push(row![outline(l, "Add rule", m(WizardMsg::RuleAdd))]);
    col.into()
}

fn choice_button<'a>(
    l: Look,
    label: &'a str,
    on: bool,
    message: WizardMsg,
) -> Element<'a, Message> {
    let p = l.pal;
    let color = if on { p.accent } else { p.muted };
    button(l.label(label, 12.5, color))
        .padding([5, 10])
        .style(theme::outline(p))
        .on_press(m(message))
        .into()
}

fn wait<'a>(l: Look, w: &'a Wizard) -> Element<'a, Message> {
    let keep = match w.kind {
        Kind::Settings(_) => "Keep the current wait",
        _ => "The usual wait",
    };
    let mut col = column![
        choice_card(
            l,
            keep,
            "Tau uses the master's setting.",
            w.wait == Wait::Keep,
            m(WizardMsg::Wait(Wait::Keep))
        ),
        choice_card(
            l,
            "Wait as long as it takes",
            "A question stays open until you answer.",
            w.wait == Wait::Never,
            m(WizardMsg::Wait(Wait::Never))
        ),
        choice_card(
            l,
            "Wait a set time",
            "After that Tau stops waiting and carries on without the permission.",
            w.wait == Wait::Seconds,
            m(WizardMsg::Wait(Wait::Seconds))
        ),
    ]
    .spacing(6);
    if w.wait == Wait::Seconds {
        let error = w
            .wait_change()
            .is_none()
            .then(|| "Enter a number from 30 to 86400".to_owned());
        col = col.push(field(
            l,
            "Seconds",
            None::<&str>,
            error,
            text_input("300", &w.wait_text)
                .on_input(|s| m(WizardMsg::WaitSeconds(s)))
                .padding([7, 10])
                .style(theme::field(l.pal)),
        ));
    }
    field(
        l,
        "How long should Tau wait for your answer?",
        None::<&str>,
        None,
        col,
    )
}
