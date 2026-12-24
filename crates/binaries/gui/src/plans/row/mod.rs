//! The line a plan leaves under its turn, and the one that opens the work on it.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::PlanChoice;
use client_state::view::{PlanStanding, PlanView, TurnView};
use iced::widget::{Space, column, row};
use iced::{Element, Fill};

use crate::app::Message;
use crate::conversation::keys::{RowId, RowKey};
use crate::icons::Icon;
use crate::theme::Type;
use crate::ui::{Spacing, ToolRow, para};

use super::card::{Fold, PlanCx, answers, body, files, refusal};
use super::{other_device, waiting};

/// A folded line for every plan `turn` proposed, but not for the one the card shows.
pub(crate) fn under_turn<'a>(
    cx: PlanCx<'a>,
    turn: &'a TurnView,
) -> impl Iterator<Item = (RowId, Element<'a, Message>)> {
    let shown = waiting(cx.view).map(|plan| plan.id);
    let plans = cx.view.plans.all.iter().map(AsRef::as_ref);
    plans
        .filter(move |plan| plan.turn == turn.id && Some(plan.id) != shown)
        .map(move |plan| (RowId::Plan(plan.id), line(cx, plan)))
}

fn line<'a>(cx: PlanCx<'a>, plan: &'a PlanView) -> Element<'a, Message> {
    let l = cx.look;
    let session = cx.view.session;
    let by = plan.decision.map(|decision| decision.by);
    let device = other_device(cx.model, session.master(), by);
    let status = client_present::plan_status(cx.view, plan, device.as_deref());
    let toggle = RowKey {
        session,
        row: RowId::Plan(plan.id),
    };
    let open = cx.toggled.contains(&toggle);
    let row = ToolRow::new(Icon::List, status, plan.title.clone())
        .sentence()
        .disclosure(open, Message::ToggleRow(toggle));
    let aside = cx.view.plan_standing(plan.id) == Some(PlanStanding::Rejected);
    // Folded plans build nothing of their text.
    let row = if open {
        let mut content =
            column![body(cx, plan, Fold::Never), files(cx, plan)].spacing(l.space(Spacing::Md));
        if aside && !client_present::turn_running(cx.view) {
            content = content.push(answers(cx, plan, &[PlanChoice::Here, PlanChoice::Fresh]));
        }
        row.body(indented(cx, content.into()))
    } else {
        row
    };
    let offer = (aside && !open).then(|| {
        let text = para(
            l,
            client_present::plan_still_open(),
            Type::Small,
            l.pal.muted,
        );
        indented(cx, text.into())
    });
    // With the answers open, they say it themselves.
    let refused = (!(open && aside))
        .then(|| refusal(cx, (session, plan.id)))
        .flatten();
    column![row.view(l), offer, refused]
        .spacing(l.space(Spacing::Xs))
        .into()
}

fn indented<'a>(cx: PlanCx<'a>, content: Element<'a, Message>) -> Element<'a, Message> {
    let l = cx.look;
    row![Space::new().width(l.space(Spacing::Xl)), content]
        .width(Fill)
        .into()
}

/// Says that `turn` carries out a plan and opens onto it; `None` for every other turn.
pub(crate) fn work<'a>(cx: PlanCx<'a>, turn: &'a TurnView) -> Option<Element<'a, Message>> {
    let start = client_present::work_start(cx.view, turn)?;
    let plan = turn.plan.and_then(|plan| cx.view.plans.get(plan));
    let toggle = RowKey {
        session: cx.view.session,
        row: RowId::Work(turn.id),
    };
    let title = plan.map(|plan| plan.title.clone()).unwrap_or_default();
    let mut row = ToolRow::new(Icon::List, client_present::work_line(start), title).sentence();
    if let Some(plan) = plan {
        let open = cx.toggled.contains(&toggle);
        row = row.disclosure(open, Message::ToggleRow(toggle));
        if open {
            let content = column![body(cx, plan, Fold::Never), files(cx, plan)];
            let content = content.spacing(cx.look.space(Spacing::Md));
            row = row.body(indented(cx, content.into()));
        }
    }
    Some(row.view(cx.look))
}
