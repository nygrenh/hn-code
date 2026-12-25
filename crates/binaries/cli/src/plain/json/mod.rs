//! NDJSON records of final transcript units, each exactly once; optionally
//! interleaved with `delta` records of streaming text (`follow --stream`).
use crate::prelude::*;

use std::collections::{HashMap, HashSet};

use client_present::{ToolKind, tool_kind};
use client_state::re_exports::{
    ApprovalId, BlockId, ItemId, MessageId, SummaryChoiceId, ToolCallId, TurnId,
};
use client_state::view::{
    ApprovalCardState, ApprovalView, BlockState, BlockView, ContentView, OpenBlock, SessionView,
    SummaryMark, SummaryState, ToolCallState, ToolCallView, ToolStatus, TranscriptEntry, TurnState,
    TurnView, WorkspaceActionState,
};
use id_base::{ContextRootId, PlanId, SummaryId};
use serde_json::{Value, json};

use super::content_text;
use crate::approval::format_rule;
use crate::output;

/// A unit already emitted as NDJSON.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Emitted {
    TurnStarted(TurnId),
    Message(MessageId),
    Block(BlockId),
    Approval(ApprovalId),
    Tool(ToolCallId),
    Action(ItemId),
    TurnFinished(TurnId),
    Plan(PlanId),
    Run(SummaryId),
    Root(ContextRootId),
    Choice(SummaryChoiceId),
    ChoiceEnd(SummaryChoiceId),
}

/// Final transcript units as NDJSON records, each exactly once.
#[derive(Debug, Default)]
pub(crate) struct JsonSink {
    emitted: HashSet<Emitted>,
    /// Whether open blocks emit `delta` records.
    deltas: bool,
    /// Byte offset each open block was streamed up to.
    streamed: HashMap<BlockId, u64>,
}

impl JsonSink {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Also emits `delta` records: text appended to the first open block.
    #[must_use]
    pub(crate) fn with_deltas(mut self, deltas: bool) -> Self {
        self.deltas = deltas;
        self
    }

    /// The text `open` gained since the last delta of `block`, as a record.
    fn delta(&mut self, turn: TurnId, block: &BlockView, open: &OpenBlock) -> Option<Value> {
        let sent = self.streamed.get(&block.id).copied().unwrap_or(0);
        let start = sent.max(open.omitted_prefix_bytes);
        let skip = usize::try_from(start - open.omitted_prefix_bytes).ok()?;
        let text = open.text.get(skip..).filter(|text| !text.is_empty())?;
        let end = start + u64::try_from(text.len()).ok()?;
        self.streamed.insert(block.id, end);
        Some(json!({
            "type": "delta",
            "turn": turn.to_string(),
            "block": block.id.to_string(),
            "kind": block.kind.wire_name(),
            "offset": start,
            "gap": start > sent,
            "text": text,
        }))
    }

    /// Records that became final in `view`, then approvals waiting behind an
    /// unfinished unit, such as those of a running script.
    pub(crate) fn records(&mut self, view: &SessionView) -> Vec<Value> {
        let mut records = self.finished(view);
        for (turn, call, approval) in super::active_approvals(view) {
            if self.emitted.contains(&Emitted::TurnStarted(turn.id))
                && self.emitted.insert(Emitted::Approval(approval.id))
            {
                records.push(approval_record(turn, call, approval));
            }
        }
        self.choices(view, &mut records);
        records
    }

    /// The question which model writes a summary when it waits, and again when it ended.
    fn choices(&mut self, view: &SessionView, records: &mut Vec<Value>) {
        let open = client_present::choice_open(view);
        for asked in &view.choices.all {
            let id = asked.question.id;
            let new = if asked.ended.is_some() {
                self.emitted.contains(&Emitted::Choice(id))
                    && self.emitted.insert(Emitted::ChoiceEnd(id))
            } else {
                open == Some(id) && self.emitted.insert(Emitted::Choice(id))
            };
            if new {
                let end = asked.ended.map(|ended| ended.end);
                let choice = output::choice_record(&asked.question, end);
                records.push(json!({ "type": "summary_choice", "choice": choice }));
            }
        }
    }

    /// Stops at the first unit still streaming, so records keep transcript order.
    fn finished(&mut self, view: &SessionView) -> Vec<Value> {
        let mut records = Vec::new();
        for action in &view.workspace_actions {
            if let WorkspaceActionState::Finished(result) = &action.state
                && self.emitted.insert(Emitted::Action(action.item))
            {
                records.push(json!({
                    "type": "workspace_action",
                    "item": action.item.to_string(),
                    "summary": action.summary,
                    "result": output::action_result(result),
                }));
            }
        }
        for turn in view.active_turns() {
            if self.emitted.insert(Emitted::TurnStarted(turn.id)) {
                records.push(turn_started(turn));
            }
            for (index, entry) in turn.entries.iter().enumerate() {
                self.summaries(view, turn, Some(index), &mut records);
                match entry {
                    TranscriptEntry::User(message) => {
                        if self.emitted.insert(Emitted::Message(message.message_id)) {
                            records.push(json!({
                                "type": "user_message",
                                "turn": turn.id.to_string(),
                                "message": message.message_id.to_string(),
                                "text": content_text(&message.content),
                            }));
                        }
                    }
                    TranscriptEntry::Block(block) => {
                        if let BlockState::Open(open) = &block.state {
                            if self.deltas
                                && let Some(delta) = self.delta(turn.id, block, open)
                            {
                                records.push(delta);
                            }
                            return records;
                        }
                        if self.emitted.insert(Emitted::Block(block.id)) {
                            records.push(block_record(turn.id, block));
                        }
                    }
                    TranscriptEntry::Tool(call) => {
                        if let Some(approval) = &call.approval
                            && self.emitted.insert(Emitted::Approval(approval.id))
                        {
                            records.push(approval_record(turn, call, approval));
                        }
                        let ToolCallState::Completed(_) = &call.state else {
                            return records;
                        };
                        if self.emitted.insert(Emitted::Tool(call.id)) {
                            records.push(tool_record(turn.id, call));
                        }
                    }
                }
            }
            self.summaries(view, turn, Some(turn.entries.len()), &mut records);
            let TurnState::Finished(finish) = &turn.state else {
                return records;
            };
            if self.emitted.insert(Emitted::TurnFinished(turn.id)) {
                let mut record = serde_json::Map::from_iter([
                    (String::from("type"), json!("turn_finished")),
                    (String::from("turn"), json!(turn.id.to_string())),
                    (String::from("outcome"), json!(finish.outcome.wire_name())),
                    (
                        String::from("failure_class"),
                        json!(finish.failure_class.map(|class| class.wire_name())),
                    ),
                    (
                        String::from("cut"),
                        json!(finish.cut.map(output::reply_cut)),
                    ),
                    (String::from("message"), json!(finish.message)),
                    (
                        String::from("provider_detail"),
                        json!(finish.provider_detail),
                    ),
                    (String::from("rounds"), json!(finish.rounds)),
                    (
                        String::from("changes"),
                        json!(finish.changes.as_deref().map(output::diff)),
                    ),
                ]);
                record.extend(output::usage_fields(turn));
                record.insert(String::from("session_cost_usd"), output::session_cost(view));
                records.push(Value::Object(record));
            }
            for plan in view.plans.all.iter().filter(|plan| plan.turn == turn.id) {
                if self.emitted.insert(Emitted::Plan(plan.id)) {
                    records.push(json!({ "type": "plan", "plan": output::plan(view, plan) }));
                }
            }
            self.summaries(view, turn, None, &mut records);
        }
        records
    }

    /// What starts or failed to start at one place of `turn`; `index` is that of the next entry.
    fn summaries(
        &mut self,
        view: &SessionView,
        turn: &TurnView,
        index: Option<usize>,
        records: &mut Vec<Value>,
    ) {
        let marks = view.summaries.marks();
        let marks =
            marks.filter(|(place, _)| place.turn == turn.id && place.index_in(turn) == index);
        for (_, mark) in marks {
            let record = match mark {
                SummaryMark::Run(run) => (!run.state.is_running()
                    && self.emitted.insert(Emitted::Run(run.id)))
                .then(|| json!({ "type": "summary_failed", "run": output::summary_run(run) })),
                SummaryMark::Root(root) => self.emitted.insert(Emitted::Root(root.id)).then(|| {
                    let text = client_present::root_text(view, root);
                    let text = text.as_ref().map(content_text);
                    let root = output::context_root(view, root, text.as_deref());
                    json!({ "type": "summary", "root": root })
                }),
            };
            records.extend(record);
        }
    }
}

fn approval_record(turn: &TurnView, call: &ToolCallView, approval: &ApprovalView) -> Value {
    json!({
        "type": "approval_requested",
        "turn": turn.id.to_string(),
        "tool_call": call.id.to_string(),
        "approval": approval.id.to_string(),
        "tool": approval.tool,
        "effects": approval.effects.iter().map(|effect| effect.wire_name()).collect::<Vec<_>>(),
        "args_preview": approval.args_preview,
        "args_complete": matches!(call.args, ContentView::Inline(_)),
        "args_size": approval.args_size,
        "proposed_diff": approval
            .proposed_diff
            .as_ref()
            .map(|diff| output::proposed_diff(diff, None)),
        "environment": approval.environment.map(|identity| identity.to_string()),
        "remember": approval.remember_scopes.iter().map(format_rule).collect::<Vec<_>>(),
        "script": call.origin.parent().map(|parent| json!({
            "tool_call": parent.to_string(),
            "ordinal": call.origin.ordinal(),
            "line": super::script_line(turn, call),
        })),
        "pending": approval.is_pending(),
    })
}

fn tool_record(turn: TurnId, call: &ToolCallView) -> Value {
    let result = match &call.state {
        ToolCallState::Completed(result) => Some(result),
        ToolCallState::Requested | ToolCallState::Running { .. } => None,
    };
    let approval = call
        .approval
        .as_ref()
        .and_then(|approval| match &approval.state {
            ApprovalCardState::Resolved(resolution) => Some(json!({
                "approval": approval.id.to_string(),
                "outcome": resolution.outcome.wire_name(),
                "by": output::actor(resolution.by),
                "reason": resolution.reason,
            })),
            ApprovalCardState::Pending => None,
        });
    let children = (tool_kind(&call.tool) == ToolKind::Script).then(|| children(call));
    json!({
        "type": "tool_call",
        "turn": turn.to_string(),
        "tool_call": call.id.to_string(),
        "tool": call.tool,
        "args": content_text(&call.args),
        "decision": call.decision.wire_name(),
        "approval": approval,
        "status": result.map(|result| result.status.wire_name()),
        "exit_code": result.and_then(|result| result.exit_code),
        "duration_ms": result.and_then(|result| result.duration_ms),
        "summary": result.map(|result| result.summary.clone()),
        "output_preview": result.map(|result| result.output_preview.clone()),
        "truncated": result.is_some_and(|result| result.truncated),
        "diff": result.and_then(|result| result.diff.as_ref()).map(output::diff),
        "children": children,
        "files": result.and_then(|result| result.child_digest.as_ref()).map(output::files),
    })
}

/// How many calls a script made and how they ended.
fn children(call: &ToolCallView) -> Value {
    let summary = &call.child_summary;
    let statuses: serde_json::Map<String, Value> = (1..)
        .zip(summary.statuses)
        .filter(|(_, count)| *count > 0)
        .map(|(code, count)| {
            (
                ToolStatus::from_code(code).wire_name().to_owned(),
                json!(count),
            )
        })
        .collect();
    json!({
        "admitted": summary.admitted,
        "completed": summary.completed,
        "statuses": statuses,
    })
}

fn turn_started(turn: &TurnView) -> Value {
    json!({
        "type": "turn_started",
        "turn": turn.id.to_string(),
        "item": turn.item_id.to_string(),
        "provider_kind": turn.provider_kind,
        "model": turn.model,
        "mode": turn.mode.wire_name(),
        "plan": turn.plan.map(|plan| plan.to_string()),
    })
}

fn block_record(turn: TurnId, block: &BlockView) -> Value {
    match &block.state {
        BlockState::Completed { content, partial } => json!({
            "type": "block",
            "turn": turn.to_string(),
            "block": block.id.to_string(),
            "kind": block.kind.wire_name(),
            "text": content_text(content),
            "partial": partial,
        }),
        BlockState::Aborted { reason } => json!({
            "type": "block_aborted",
            "turn": turn.to_string(),
            "block": block.id.to_string(),
            "kind": block.kind.wire_name(),
            "reason": reason.wire_name(),
        }),
        BlockState::Open(_) => json!({
            "type": "block_ended",
            "turn": turn.to_string(),
            "block": block.id.to_string(),
        }),
    }
}
