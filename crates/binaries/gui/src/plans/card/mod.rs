//! The card of a plan that waits: the whole plan, a note and the three answers.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::PlanChoice;
use client_state::view::{
    ContextUsage, IntentFailure, PlanRefusal, PlanView, SessionPermissions, SessionView,
    UsageFreshness,
};
use iced::widget::{Space, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::conversation::keys::{RowId, RowKey};
use crate::conversation::prepared::PreparedPlan;
use crate::files::{FilesMsg, Place};
use crate::icons::{Icon, icon};
use crate::theme::{self, IconSize, Radius, Type};
use crate::ui::{
    Action, ActionKind, ActionState, Ctx, Field, FieldState, SEMIBOLD, SizeClass, Spacing,
    markdown_document, para,
};

use super::{Key, PlanMsg, PlansUi, note_id, other_device, target};

/// What a card or a plan's line needs besides the plan.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PlanCx<'a> {
    pub(crate) look: Ctx,
    pub(crate) view: &'a SessionView,
    pub(crate) model: &'a crate::model::Model,
    pub(crate) plans: &'a PlansUi,
    /// Its texts, parsed ahead.
    pub(crate) prepared: Option<&'a crate::conversation::prepared::PreparedSession>,
    pub(crate) toggled: &'a std::collections::HashSet<RowKey>,
    pub(crate) permissions: Option<SessionPermissions>,
    /// Whether intents reach a runtime.
    pub(crate) connected: bool,
}

/// The card of the waiting plan, at the end of the transcript.
pub(crate) fn card<'a>(cx: PlanCx<'a>, plan: &'a PlanView) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    crate::perf::count(|c| c.plan_cards += 1);
    let key = (cx.view.session, plan.id);
    let head = row![
        icon(Icon::List, l.icon_size(IconSize::Lg), p.accent),
        para(
            l,
            client_present::plan_heading(plan.version),
            Type::Body,
            p.muted
        ),
        Space::new().width(Fill),
        para(l, client_present::plan_ready(), Type::Small, p.muted),
    ]
    .spacing(l.space(Spacing::Md))
    .align_y(Center);
    let content = column![
        head,
        para(l, plan.title.as_str(), Type::Heading, p.text).font(SEMIBOLD),
        body(cx, plan, Fold::Long),
        files(cx, plan),
        answers(cx, plan, &PlanChoice::ALL),
    ]
    .spacing(l.space(Spacing::Md))
    .width(Fill);
    let card = container(content)
        .padding(l.space(match l.size {
            SizeClass::Compact => Spacing::Md,
            SizeClass::Medium | SizeClass::Wide => Spacing::Lg,
        }))
        .width(Fill)
        .style(theme::outlined(
            p,
            p.surface,
            p.accent,
            l.radius(Radius::Xl),
        ));
    // Another plan must not inherit the note's cursor or a pressed button.
    crate::app::layers::item_gate(card.into(), note_id(key))
}

/// Whether a long plan starts folded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Fold {
    /// Its start shows, with a button for the rest.
    Long,
    /// All of it shows.
    Never,
}

/// The plan as Markdown.
pub(super) fn body<'a>(cx: PlanCx<'a>, plan: &'a PlanView, fold: Fold) -> Element<'a, Message> {
    let l = cx.look;
    let id = format!("plan:{}:{}", cx.view.session.id(), plan.id);
    let Some(prepared) = cx.prepared.and_then(|session| session.plan(plan.id)) else {
        crate::perf::count(|c| c.prepared_misses += 1);
        return crate::ui::markdown(l, &plan.body, &id, Type::Prose, l.pal.text);
    };
    let whole = RowKey {
        session: cx.view.session,
        row: RowId::PlanWhole(plan.id),
    };
    let text = |doc| markdown_document(l, doc, &id, Type::Prose, l.pal.text, Fill);
    let start = prepared.start.as_ref().filter(|_| fold == Fold::Long);
    let Some(start) = start else {
        return text(&prepared.doc);
    };
    let open = cx.toggled.contains(&whole);
    let label = if open {
        client_present::plan_show_less()
    } else {
        client_present::plan_show_all()
    };
    let more = Action::new(
        label,
        ActionKind::Ghost,
        ActionState::Enabled(Message::ToggleRow(whole)),
    )
    .icon(if open {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    });
    column![text(if open { &prepared.doc } else { start }), more.view(l)]
        .spacing(l.space(Spacing::Sm))
        .into()
}

/// Opens the scratch files that the plan names, and the folder itself.
pub(super) fn files<'a>(cx: PlanCx<'a>, plan: &PlanView) -> Element<'a, Message> {
    let l = cx.look;
    let session = cx.view.session;
    let open = |label: String, icon, place| {
        let press = Message::Files(FilesMsg::Open(session, place));
        Action::new(label, ActionKind::Ghost, ActionState::Enabled(press))
            .icon(icon)
            .view(l)
    };
    let prepared = cx.prepared.and_then(|session| session.plan(plan.id));
    let named = prepared.map_or(&[][..], |prepared| &prepared.files);
    let buttons = named
        .iter()
        .map(|path| {
            let label = format!("Open {}", client_present::visible_name(path));
            open(label, Icon::File, Place::Plan(path.clone()))
        })
        .chain([open(
            client_present::scratch_title().to_owned(),
            Icon::Folder,
            Place::Folder,
        )]);
    let buttons = row(buttons).spacing(l.space(Spacing::Sm)).wrap();
    let note = (!named.is_empty()).then(|| {
        para(
            l,
            client_present::scratch_in_plan(),
            Type::Small,
            l.pal.muted,
        )
    });
    column![note, buttons].spacing(l.space(Spacing::Xs)).into()
}

/// The note, the buttons and what each does, or how the answer stands.
pub(super) fn answers<'a>(
    cx: PlanCx<'a>,
    plan: &'a PlanView,
    choices: &[PlanChoice],
) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    let key = (cx.view.session, plan.id);
    if let Some(pending) = cx.model.pending_for(target(key)) {
        return para(
            l,
            client_present::plan_sending(&pending.state),
            Type::Body,
            p.muted,
        )
        .into();
    }
    let Some(leaf) = cx.view.active_leaf.filter(|_| cx.connected) else {
        return para(l, "Connect hn-code to answer", Type::Body, p.muted).into();
    };
    let note = Field::new(
        l,
        client_present::plan_note_hint(),
        "",
        cx.plans.note(key),
        FieldState::Editable(Box::new(move |text| {
            Message::Plan(PlanMsg::Note(key, text))
        })),
    )
    .id(note_id(key));
    let button = |choice: PlanChoice| {
        Action::new(
            choice.label(),
            // All alike, so that none looks like the one to take.
            ActionKind::Secondary,
            ActionState::Enabled(Message::Plan(PlanMsg::Answer(key, leaf, choice))),
        )
        .id(answer_id(key, choice))
        .view(l)
    };
    let buttons = row(choices.iter().copied().map(button))
        .spacing(l.space(Spacing::Sm))
        .wrap();
    let usage = cx.view.context_usage();
    let starts = |choice: &&PlanChoice| **choice != PlanChoice::Aside;
    let mode = client_present::plan_mode_effect(cx.permissions);
    let line = |choice: &PlanChoice| effect(l, *choice, usage);
    // "Both" is about the two ways to start, so it follows them.
    let effects = choices
        .iter()
        .filter(starts)
        .map(line)
        .chain([para(l, mode, Type::Small, p.muted).into()])
        .chain(choices.iter().filter(|choice| !starts(choice)).map(line));
    let effects = column(effects).spacing(l.space(Spacing::Xs));
    column![refusal(cx, key), note, buttons, effects]
        .spacing(l.space(Spacing::Md))
        .into()
}

/// Names an answer button.
pub(crate) fn answer_id((session, plan): Key, choice: PlanChoice) -> String {
    let choice = match choice {
        PlanChoice::Here => "here",
        PlanChoice::Fresh => "fresh",
        PlanChoice::Aside => "aside",
    };
    format!("plan-{choice}:{}:{}:{plan}", session.master(), session.id())
}

/// `Start here: keeps this conversation.`
fn effect<'a>(
    l: Ctx,
    choice: PlanChoice,
    usage: Option<(&ContextUsage, UsageFreshness)>,
) -> Element<'a, Message> {
    let text = format!("{}: {}", choice.label(), choice.effect(usage));
    para(l, text, Type::Small, l.pal.muted).into()
}

/// Why this window's answer was not taken, as long as that still matters.
pub(super) fn refusal<'a>(cx: PlanCx<'a>, key: Key) -> Option<Element<'a, Message>> {
    let failure = cx.model.outcome_for(target(key))?.result.as_ref().err()?;
    let l = cx.look;
    let text = match failure {
        // A plan is only answered while nothing runs, so this passed.
        IntentFailure::PlanRefused(PlanRefusal::TurnRunning)
            if !client_present::turn_running(cx.view) =>
        {
            return None;
        }
        IntentFailure::PlanRefused(refusal) => {
            let by = match refusal {
                PlanRefusal::Decided { by, .. } => *by,
                PlanRefusal::Superseded
                | PlanRefusal::LeafMoved
                | PlanRefusal::TurnRunning
                | PlanRefusal::LaneNotEmpty => None,
            };
            let device = other_device(cx.model, key.0.master(), by);
            client_present::plan_refusal(*refusal, device.as_deref())
        }
        other => client_present::failure(other, Some(key.0.master())),
    };
    let detail = text.detail.map(String::from);
    let text = crate::errors::sentences([text.headline.into_owned()].into_iter().chain(detail));
    Some(
        row![
            icon(Icon::Alert, l.icon_size(IconSize::Sm), l.pal.amber),
            para(l, text, Type::Body, l.pal.text).width(Fill),
        ]
        .spacing(l.space(Spacing::Sm))
        .align_y(Center)
        .into(),
    )
}
