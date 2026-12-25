//! The marker of a summary in the transcript.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::SummaryMarker;
use client_state::re_exports::TurnId;
use client_state::view::{
    ContextChoice, ContextRootView, ContextSeed, ItemKind, SummaryCause, SummaryState, SummaryView,
    TurnView,
};
use iced::widget::{Space, column, container, row};
use iced::{Center, Element, Fill};
use id_base::ContextRootId;

use crate::app::{CommandId, Message};
use crate::conversation::keys::{RowId, RowKey};
use crate::conversation::prepared::{MarkId, PreparedMark, Spot};
use crate::icons::{Icon, icon};
use crate::plans::PlanCx;
use crate::theme::{self, IconSize, Radius, Type};
use crate::ui::{
    Action, ActionKind, ActionState, Ctx, SEMIBOLD, Spacing, Tip, TipPosition, markdown_document,
    para,
};

use super::{SummariesUi, SummaryMsg, Text, busy, waits};

/// What a marker needs besides the mark.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SummaryCx<'a> {
    pub(crate) plans: PlanCx<'a>,
    pub(crate) summaries: &'a SummariesUi,
}

/// The markers that stand at `spot` of `turn`.
pub(crate) fn marks<'a>(
    cx: SummaryCx<'a>,
    turn: &'a TurnView,
    spot: Spot,
) -> impl Iterator<Item = (RowId, Element<'a, Message>)> {
    let marks = cx.plans.prepared.map(|it| it.summaries().marks(turn.id));
    let here = marks.into_iter().flatten();
    here.filter(move |mark| mark.spot(turn) == spot)
        .filter_map(move |mark| {
            let summaries = &cx.plans.view.summaries;
            Some(match mark.id {
                MarkId::Run(id) => (RowId::Summary(id), run(cx, summaries.run(id)?, mark)),
                MarkId::Root(id) => (RowId::Root(id), root(cx, summaries.root(id)?, mark)),
            })
        })
}

/// The box around a marker: its title, its lines, its buttons and what is open below.
fn boxed<'a>(
    l: Ctx,
    marker: &'a SummaryMarker,
    buttons: Vec<Element<'a, Message>>,
    open: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let p = l.pal;
    let head = row![
        icon(Icon::Fold, l.icon_size(IconSize::Md), p.muted),
        para(l, marker.title.as_str(), Type::Body, p.text).font(SEMIBOLD),
    ]
    .spacing(l.space(Spacing::Sm))
    .align_y(Center);
    let lines = marker.lines.iter();
    let lines = lines.map(|line| para(l, line.as_str(), Type::Small, p.muted).into());
    let buttons = (!buttons.is_empty()).then(|| row(buttons).spacing(l.space(Spacing::Sm)).wrap());
    let content = column![
        head,
        column(lines).spacing(l.space(Spacing::Xs)),
        buttons,
        open,
    ]
    .spacing(l.space(Spacing::Sm))
    .width(Fill);
    container(content)
        .padding(l.space(Spacing::Md))
        .width(Fill)
        .style(theme::bordered(p, p.surface, l.radius(Radius::Lg)))
        .into()
}

fn run<'a>(
    cx: SummaryCx<'a>,
    run: &'a SummaryView,
    mark: &'a PreparedMark,
) -> Element<'a, Message> {
    let l = cx.plans.look;
    let view = cx.plans.view;
    let runs = &view.summaries.runs;
    let button = match run.state {
        SummaryState::Running { .. } => {
            let press = ActionState::Enabled(CommandId::Stop.press());
            let stop = Action::new(client_present::summary_stop(), ActionKind::Secondary, press);
            Some(stop.icon(Icon::Square))
        }
        // Only the last attempt that a person asked for is worth repeating.
        SummaryState::Failed { .. }
            if run.cause == SummaryCause::Command
                && runs.last().is_some_and(|last| last.id == run.id) =>
        {
            let press = if busy(cx.plans.model, view) {
                ActionState::Pending
            } else {
                ActionState::Enabled(Message::Summary(SummaryMsg::Ask(run.focus.clone())))
            };
            Some(Action::new("Try again", ActionKind::Secondary, press))
        }
        SummaryState::Failed { .. } | SummaryState::Written { .. } => None,
    };
    let button = button.filter(|_| cx.plans.connected);
    let button = button.map(|button| button.id(format!("summary-run:{}", run.id)).view(l));
    boxed(l, &mark.marker, button.into_iter().collect(), None)
}

fn root<'a>(
    cx: SummaryCx<'a>,
    root: &'a ContextRootView,
    mark: &'a PreparedMark,
) -> Element<'a, Message> {
    let l = cx.plans.look;
    let key = RowKey {
        session: cx.plans.view.session,
        row: RowId::Root(root.id),
    };
    let open = cx.plans.toggled.contains(&key);
    // The line above a plan's marker opens onto the plan.
    let show = (root.seed != ContextSeed::Plan).then(|| {
        let (label, icon) = if open {
            (client_present::summary_hide(), Icon::ChevronDown)
        } else {
            (client_present::summary_show(), Icon::ChevronRight)
        };
        let press = ActionState::Enabled(Message::ToggleRow(key));
        let show = Action::new(label, ActionKind::Ghost, press).icon(icon);
        show.id(format!("summary-text:{}", root.id)).view(l)
    });
    let select = select(cx, root).map(|action| action.view(l));
    let text = (open && root.seed != ContextSeed::Plan).then(|| text(cx, root));
    let buttons = show.into_iter().chain(select).collect();
    boxed(l, &mark.marker, buttons, text)
}

/// Undo on the root in use, redo on the one that can come back.
fn select(cx: SummaryCx<'_>, root: &ContextRootView) -> Option<Action> {
    let session = cx.plans.view.session;
    let choices = cx.plans.prepared?.summaries();
    let redo = choices.redo.filter(|choice| choice.root == Some(root.id));
    let undo = choices.undo.filter(|_| choices.current == Some(root.id));
    let (choice, label, effect) = match (undo, redo) {
        (Some(choice), _) => (
            choice,
            client_present::undo_label(&root.seed),
            client_present::undo_effect(&root.seed),
        ),
        (None, Some(choice)) => (
            choice,
            client_present::redo_label(&root.seed),
            client_present::redo_effect(&root.seed),
        ),
        (None, None) => return None,
    };
    if !cx.plans.connected {
        return None;
    }
    let press = if waits(cx.plans.model, session, ItemKind::SelectContextRoot) {
        ActionState::Pending
    } else {
        ActionState::Enabled(Message::Summary(SummaryMsg::Select(session, choice)))
    };
    let tip = Tip::new(effect).position(TipPosition::Top);
    let action = Action::new(label, ActionKind::Secondary, press).tip(tip);
    Some(action.id(format!("summary-select:{}", root.id)))
}

/// The text the model reads, who wrote it and what it still reads as it was written.
fn text<'a>(cx: SummaryCx<'a>, root: &'a ContextRootView) -> Element<'a, Message> {
    let l = cx.plans.look;
    let p = l.pal;
    let session = cx.plans.view.session;
    let Some(prepared) = cx
        .plans
        .prepared
        .and_then(|it| it.summaries().root(root.id))
    else {
        crate::perf::count(|c| c.prepared_misses += 1);
        return Space::new().into();
    };
    let note = |text: &'static str| para(l, text, Type::Small, p.muted).into();
    let read = cx.summaries.texts.get(&(session, root.id));
    let doc = prepared.doc.as_ref().or(match read {
        Some(Text::Ready(doc)) => Some(doc.as_ref()),
        _ => None,
    });
    let body: Element<'a, Message> = match (doc, read) {
        (Some(doc), _) => {
            let id = format!("summary:{}:{}", session.id(), root.id);
            markdown_document(l, doc, &id, Type::Prose, p.text, Fill)
        }
        (None, Some(Text::Failed)) => {
            note("The summary could not be read. Hide it and show it again to retry.")
        }
        (None, _) if cx.plans.connected => note("Reading the summary…"),
        (None, _) => note("Connect hn-code to read the summary"),
    };
    let author = prepared.author.as_deref();
    let author = author.map(|author| para(l, author, Type::Small, p.muted));
    let kept = (!prepared.kept.is_empty()).then(|| {
        let lines = prepared.kept.iter();
        let lines = lines.map(|line| para(l, line.as_str(), Type::Small, p.text).into());
        let heading = para(l, client_present::KEPT_HEADING, Type::Small, p.text).font(SEMIBOLD);
        column![heading].extend(lines).spacing(l.space(Spacing::Xs))
    });
    column![author, body, kept]
        .spacing(l.space(Spacing::Md))
        .width(Fill)
        .into()
}
