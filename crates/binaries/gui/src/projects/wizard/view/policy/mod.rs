//! The permissions and title pages.
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use client_state::view::{Mode, ToolEffect};
use iced::widget::{Space, column, row};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::icons::Icon;
use crate::theme;
use crate::ui::{
    Action, ActionBar, ActionKind, ActionState, Callout, Choice, Ctx, Field, FieldState, Line,
    Tone, choice,
};
use crate::wizard::{choice_card, field, outline};

use super::super::check::Field as DraftField;
use super::super::{
    EFFECTS, Preset, RuleKind, Wait, Wizard, WizardMsg, describe, describe_existing, effect_label,
};
use super::{input, m};

pub(super) fn permissions<'a>(_app: &'a App, l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![].spacing(l.space(Spacing::Lg));
    if w.inputs().mode != Mode::Agent {
        col = col.push(l.label(
            "In this mode hn-code cannot change anything, so these only matter if you switch to Agent later.",
            Type::Small,
            p.muted,
        ));
    }
    let now = w
        .existing
        .as_deref()
        .map(|rules| client_state::view::SessionPermissions::of(rules, w.environment));
    if let Some(now) = now {
        col = col.push(allowed_now(l, now));
    }
    let has_rules = w.existing.as_ref().is_some_and(|rules| !rules.is_empty());
    let mut presets = column![].spacing(l.space(Spacing::Sm));
    for (preset, title, detail) in [
        (
            Preset::Ask,
            client_present::add_nothing(has_rules),
            "hn-code asks before it edits or runs anything that is not already allowed.",
        ),
        (
            Preset::Reads,
            "Let it read without asking",
            "hn-code may read project files freely. Anything else still needs your answer.",
        ),
        (
            Preset::Edits,
            "Let it read and edit without asking",
            "hn-code may read and edit project files freely. Running commands still needs your answer.",
        ),
        (
            Preset::Commands,
            "Let it read, edit and run commands without asking",
            "hn-code may do all of that on its own. Commands can change anything on this computer.",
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
            w.inputs().preset == preset,
            m(WizardMsg::Preset(preset)),
        ));
    }
    col = col.push(field(
        l,
        "What may hn-code do without asking?",
        Some("Rules apply to this session only."),
        None,
        presets,
    ));
    if w.inputs().preset == Preset::Custom {
        col = col.push(rules(l, w));
    }
    let scoped = w
        .rules_missing()
        .iter()
        .any(|rule| rule.environment.is_some());
    if scoped {
        let scope = client_present::rule_scope(ToolEffect::RunProcess, w.environment);
        col = col.push(crate::ui::para(
            l,
            format!("Commands stay allowed only {}.", scope.unwrap_or_default()),
            Type::Small,
            p.muted,
        ));
    }
    col = col.push(current(l, w));
    col.into()
}

/// What the session may do without asking right now, as a summary rather than options.
fn allowed_now<'a>(l: Ctx, now: client_state::view::SessionPermissions) -> Element<'a, Message> {
    let lines = client_present::session_permissions_lines(now)
        .into_iter()
        .map(|line| match line.detail {
            Some(detail) => format!("{} {detail}", line.headline),
            None => line.headline.into_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    Callout::new(
        Tone::Neutral,
        client_present::session_permissions_now()
            .headline
            .into_owned(),
    )
    .icon(Icon::Shield)
    .body(lines)
    .view(l)
}

/// The session's existing rules, each with a Remove toggle.
fn current<'a>(l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    let p = l.pal;
    let body: Element<'a, Message> = match (&w.existing, w.rules_failed) {
        (Some(rules), _) if rules.is_empty() => l
            .label("This session has no rules yet.", Type::Small, p.muted)
            .into(),
        (Some(rules), _) => {
            let mut col = column![].spacing(l.space(Spacing::Md));
            for rule in rules {
                let text = describe_existing(rule);
                let marked = w.inputs().remove.contains(&rule.id);
                let label = if marked { "Keep it" } else { "Remove" };
                let edit = Action::new(
                    label,
                    ActionKind::Secondary,
                    ActionState::Enabled(m(WizardMsg::RuleToggle(rule.id))),
                );
                col = col.push(ActionBar::new(l, Line::new(l, text), [edit]));
                if let Some(why) = client_present::inactive_rule(rule, w.environment) {
                    col = col.push(crate::ui::para(
                        l,
                        crate::errors::wording_text(why),
                        Type::Caption,
                        p.muted,
                    ));
                }
            }
            col.into()
        }
        (None, true) => row![
            l.label("Could not read the current rules.", Type::Small, p.red),
            Space::new().width(Fill),
            outline(l, "Try again", m(WizardMsg::ReloadRules)),
        ]
        .into(),
        (None, false) => l
            .label("Reading the current rules…", Type::Small, p.muted)
            .into(),
    };
    field(
        l,
        "Rules the session has now",
        Some("Removed rules stop applying once you save."),
        None,
        body,
    )
}

fn rules<'a>(l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![].spacing(l.space(Spacing::Md));
    for (index, rule) in w.inputs().rules.iter().enumerate() {
        col = col.push(
            row![
                l.label(describe(rule), Type::Small, p.text),
                Space::new().width(Fill),
                outline(l, "Remove", m(WizardMsg::RuleRemove(index))),
            ]
            .align_y(Center),
        );
    }
    let effects = choice(
        l,
        EFFECTS.map(|effect| {
            Choice::new(
                effect_label(effect),
                ActionState::Enabled(m(WizardMsg::RuleEffect(effect))),
            )
        }),
        EFFECTS
            .iter()
            .position(|effect| *effect == w.inputs().rule.effect),
    );
    let kinds = choice(
        l,
        RuleKind::ALL.map(|kind| {
            Choice::new(
                kind.label(),
                ActionState::Enabled(m(WizardMsg::RuleKind(kind))),
            )
        }),
        RuleKind::ALL
            .iter()
            .position(|kind| *kind == w.inputs().rule.kind),
    );
    col = col.push(field(
        l,
        "Tool",
        Some("A tool name, or * for any tool."),
        None,
        input(l, None, "*", &w.inputs().rule.tool, WizardMsg::RuleTool),
    ));
    col = col.push(field(l, "What it may do", None::<&str>, None, effects));
    col = col.push(field(l, "When", None::<&str>, None, kinds));
    if w.inputs().rule.kind != RuleKind::Any {
        let hint = if w.inputs().rule.kind == RuleKind::Command {
            "cargo test"
        } else {
            "src/**"
        };
        col = col.push(input(
            l,
            None,
            hint,
            &w.inputs().rule.text,
            WizardMsg::RuleText,
        ));
    }
    if let Some(error) = &w.rule_error {
        col = col.push(crate::ui::para(
            l,
            crate::errors::wording_text(error.wording()),
            Type::Small,
            p.red,
        ));
    }
    col = col.push(row![outline(l, "Add rule", m(WizardMsg::RuleAdd))]);
    col.into()
}

pub(super) fn wait<'a>(l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    let mut col = column![].spacing(l.space(Spacing::Sm));
    col = col
        .push(choice_card(
            l,
            "Wait as long as it takes",
            "A question stays open until you answer.",
            w.inputs().wait == Wait::Never,
            m(WizardMsg::Wait(Wait::Never)),
        ))
        .push(choice_card(
            l,
            "Wait a set time",
            "After that hn-code stops waiting and carries on without the permission.",
            w.inputs().wait == Wait::Seconds,
            m(WizardMsg::Wait(Wait::Seconds)),
        ));
    if w.inputs().wait == Wait::Seconds {
        let error = w.field_issue(DraftField::Wait);
        col = col.push(field(
            l,
            "Seconds",
            None::<&str>,
            error,
            Field::new(
                l,
                "Wait in seconds",
                "300",
                &w.inputs().wait_text,
                FieldState::Editable(Box::new(|s| m(WizardMsg::WaitSeconds(s)))),
            )
            .quiet()
            .id(DraftField::Wait.input_id()),
        ));
    }
    field(
        l,
        "How long should hn-code wait for your answer?",
        None::<&str>,
        None,
        col,
    )
}
