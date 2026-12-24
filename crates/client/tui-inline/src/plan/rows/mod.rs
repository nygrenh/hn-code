//! What plans leave in scrollback: the proposal and the start of the work on it.
use crate::prelude::*;

use client_present::{
    plan_heading, plan_status, scratch_beside_plan, scratch_paths, work_line, work_start,
};
use client_state::view::{BranchPosition, PlanStanding, PlanView, SessionView, TurnView};

use crate::committer::with_branch;
use crate::text::wrap_rows;

/// The whole plan, or one line for a version that was already replaced.
pub(crate) fn plan_rows(view: &SessionView, plan: &PlanView, width: WrapWidth) -> Vec<Row> {
    let heading = format!("{}: {}", plan_heading(plan.version), plan.title);
    let standing = view.plan_standing(plan.id);
    if matches!(standing, Some(PlanStanding::Superseded { .. })) {
        let status = plan_status(view, plan, None);
        return wrap_rows(&format!("{heading}. {status}"), width, RowStyle::Dim);
    }
    let mut rows = wrap_rows(&heading, width, RowStyle::Bold);
    rows.push(Row::blank());
    rows.extend(wrap_rows(&plan.body, width, RowStyle::Plain));
    // Plain output has no such command.
    if width != WrapWidth::Unbounded {
        for path in scratch_paths(&plan.body, view.scratch_root.as_deref()) {
            let open = format!("/files {path} opens this file. {}", scratch_beside_plan());
            rows.extend(wrap_rows(&open, width, RowStyle::Dim));
        }
    }
    if standing == Some(PlanStanding::Rejected) {
        rows.extend(wrap_rows(
            &plan_status(view, plan, None),
            width,
            RowStyle::Dim,
        ));
    }
    rows
}

/// Stands before the first message of a turn that carries out a plan.
pub(crate) fn work_rows(
    view: &SessionView,
    turn: &TurnView,
    branch: Option<BranchPosition>,
    width: WrapWidth,
) -> Vec<Row> {
    let Some(start) = work_start(view, turn) else {
        return Vec::new();
    };
    let title = turn.plan.and_then(|plan| view.plans.get(plan));
    let line = title.map_or_else(
        || work_line(start).to_owned(),
        |plan| format!("{}: {}", work_line(start), plan.title),
    );
    wrap_rows(&with_branch(branch, &line), width, RowStyle::Accent)
}
