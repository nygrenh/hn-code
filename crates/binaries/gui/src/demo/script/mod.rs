//! A running script whose children wait, run and queue at once.
use crate::prelude::*;

use client_state::re_exports::{ApprovalId, AttemptId, ToolCallId, ToolDeadline, ToolOrigin};
use client_state::view::{
    AllowRule, ChildSummaryView, LiveOutput, RuleMatcher, ToolCallState, ToolCallView, ToolEffect,
};

use super::tools::{call, pending};
use super::{at, id};

/// Children that finished before the ones in flight.
pub(crate) const FINISHED: u32 = 12;
/// Of the finished children, how many failed.
const FAILED: u32 = 2;

const ARGS: &str = r##"{"code":"# Run every suite and format what changed\nsuites = await tools.search(pattern=\"étape\")\nresults = await asyncio.gather(*[\n    tools.run_command(command=f\"cargo test {suite}\")\n    for suite in suites\n])\nprint(len(results))"}"##;

fn child_id(n: u32) -> ToolCallId {
    ToolCallId::from_bytes(id(17, n))
}

fn running(n: u32) -> Result<ToolCallState, Error> {
    Ok(ToolCallState::Running {
        attempt: AttemptId::from_bytes(id(18, n)),
        deadline_ms: 600_000,
        deadline_class: ToolDeadline::Native,
        started_at: at(-1)?,
        output: LiveOutput::default(),
    })
}

/// Child `n`: every third waits for approval, the next runs and the last is queued.
fn child(parent: ToolCallId, n: u32) -> Result<ToolCallView, Error> {
    let command = format!("cargo test étape_{n}");
    let args = format!(r#"{{"command":"{command}"}}"#);
    let mut view = call(
        child_id(n),
        "run_command",
        ToolEffect::RunProcess,
        &args,
        ToolCallState::Requested,
    )?;
    view.origin = ToolOrigin::Script {
        parent,
        ordinal: FINISHED.saturating_add(n),
        line_hint: Some(4),
    };
    view.requested_seq = 100 + u64::from(n);
    match n % 3 {
        0 => {
            let rule = |matcher| AllowRule {
                tool: "run_command".into(),
                effect: ToolEffect::RunProcess,
                matcher,
                environment: None,
            };
            let offers = vec![
                rule(RuleMatcher::ArgvPrefix(vec!["cargo".into(), "test".into()])),
                rule(RuleMatcher::Any),
            ];
            pending(&mut view, ApprovalId::from_bytes(id(19, n)), offers);
        }
        1 => view.state = running(n)?,
        _ => {}
    }
    Ok(view)
}

/// A running script and its `children` in flight.
pub(crate) fn gather(children: u32) -> Result<(ToolCallView, Vec<ToolCallView>), Error> {
    let parent = ToolCallId::from_bytes(id(16, 1));
    let mut script = call(
        parent,
        "run_script",
        ToolEffect::Delegates,
        ARGS,
        running(0)?,
    )?;
    script.requested_seq = 20;
    let live = (0..children)
        .map(|n| child(parent, n))
        .collect::<Result<Vec<_>, _>>()?;
    let waiting = live.iter().filter(|call| call.approval.is_some()).count();
    let started = live
        .iter()
        .filter(|call| matches!(call.state, ToolCallState::Running { .. }))
        .count();
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let mut statuses = [0; 10];
    statuses[0] = FINISHED - FAILED;
    statuses[1] = FAILED;
    script.child_summary = ChildSummaryView {
        admitted: FINISHED.saturating_add(children),
        completed: FINISHED,
        pending: count(waiting),
        started: FINISHED.saturating_add(count(started)),
        latest: live.last().map(|call| call.id),
        latest_tool: Some("run_command".into()),
        latest_subject: children
            .checked_sub(1)
            .map(|n| format!("cargo test étape_{n}")),
        latest_status: None,
        statuses,
        ..ChildSummaryView::default()
    };
    Ok((script, live))
}
