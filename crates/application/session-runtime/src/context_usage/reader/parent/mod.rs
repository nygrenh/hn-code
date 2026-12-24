//! How the parent of a turn ended, with the calls of a script that could not report them itself.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::{KeptCall, RUN_SCRIPT_NAME};
use event_records::ChildGroup;
use session::{
    CallFilter, CallHead, SessionDb, TurnState,
    re_exports::{Effects, ToolStatus, TurnId},
    subject_text,
};
use turn_engine::{CutOff, ParentEnd};

/// Most calls the note names of each kind.
const MAX_NAMED: usize = 3;
/// Most calls of the script that are looked at.
const MAX_CALLS: u32 = 256;

pub(super) async fn end(
    db: &dyn SessionDb,
    turn: TurnId,
) -> Result<Option<ParentEnd>, session::Error> {
    let Some(parent) = db.parent_turn(turn).await? else {
        return Ok(None);
    };
    let cut_off = if matches!(parent.state, TurnState::Completed | TurnState::CutOff) {
        CutOff::default()
    } else {
        cut_off(db, parent.turn).await?
    };
    Ok(Some(ParentEnd {
        state: parent.state,
        failure_class: parent.failure_class,
        effects: parent.effects,
        omitted_calls: parent.omitted_calls,
        cut_off,
    }))
}

async fn cut_off(db: &dyn SessionDb, turn: TurnId) -> Result<CutOff, session::Error> {
    let scripts = CallFilter {
        turn: Some(turn),
        tool: Some(RUN_SCRIPT_NAME.to_owned()),
        ..CallFilter::default()
    };
    let last = db.branch_calls(turn, scripts, 1).await?.pop();
    let Some(script) = last.filter(|script| ended_early(script.status)) else {
        return Ok(CutOff::default());
    };
    let calls = CallFilter {
        parent: Some(script.tool_call_id),
        ..CallFilter::default()
    };
    let calls = db.branch_calls(turn, calls, MAX_CALLS).await?;
    let done = |call: &&CallHead| {
        matches!(call.status, Some(ToolStatus::Ok | ToolStatus::Error)) && call.kept_bytes > 0
    };
    let mut finished: Vec<(u8, KeptCall)> = calls
        .iter()
        .filter(done)
        .filter_map(|call| Some((worth(call)?, kept(call))))
        .collect();
    finished.sort_by_key(|(worth, call)| std::cmp::Reverse((*worth, call.size)));
    let unfinished = calls
        .iter()
        .filter(|call| {
            call.started
                && call.partial_effects == Effects::Possible
                && (ended_early(call.status) || call.status == Some(ToolStatus::TimedOut))
        })
        .map(kept)
        .take(MAX_NAMED)
        .collect();
    Ok(CutOff {
        more: finished.len().saturating_sub(MAX_NAMED),
        finished: finished
            .into_iter()
            .take(MAX_NAMED)
            .map(|(_, call)| call)
            .collect(),
        unfinished,
    })
}

const fn ended_early(status: Option<ToolStatus>) -> bool {
    matches!(
        status,
        Some(ToolStatus::Cancelled | ToolStatus::Interrupted)
    )
}

/// How much a finished call matters to the next turn; `None` for a read, which is cheap to repeat.
fn worth(call: &CallHead) -> Option<u8> {
    match ChildGroup::from_name(call.tool_name.as_str()) {
        ChildGroup::ReadFile | ChildGroup::Search => None,
        ChildGroup::Edit | ChildGroup::Write => Some(0),
        ChildGroup::RunCommand | ChildGroup::Other => Some(1),
    }
}

fn kept(call: &CallHead) -> KeptCall {
    KeptCall {
        call_id: call.tool_call_id,
        tool: call.tool_name.as_str().to_owned(),
        subject: subject_text(&call.subject),
        size: call.kept_bytes,
        exit_code: call.exit_code,
    }
}
