//! A large generated session for work counters and timing.
use crate::prelude::*;

use std::fmt::Write as _;
use std::sync::Arc;

use client_state::view::{
    BlockKind, BlockState, OpenBlock, StreamState, TranscriptEntry, TurnFinish, TurnOutcome,
    TurnState, TurnView,
};

use crate::live::prepare::Preparer;
use crate::model::Model;

use super::transcript::{block, tool_row, turn, user};
use super::{at, script, text, tools};

/// How big the session is. Every text is non-ASCII, so its shaping is traced.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spec {
    pub(crate) turns: u32,
    pub(crate) code_lines: u32,
    pub(crate) table_rows: u32,
    pub(crate) output_lines: u32,
    /// Calls in flight under a script in the last turn; 0 leaves the script out.
    pub(crate) children: u32,
}

impl Default for Spec {
    fn default() -> Self {
        Self {
            turns: 1_000,
            code_lines: 40,
            table_rows: 8,
            output_lines: 30,
            children: 50,
        }
    }
}

/// The end of the last turn's open block; streaming appends to it.
pub(crate) const OPEN_TEXT: &str = "Still writing the résumé of the last change";

fn lines(count: u32, line: impl Fn(u32) -> String) -> String {
    (0..count).map(line).collect::<Vec<_>>().join("\n")
}

fn prose(n: u32, spec: Spec) -> String {
    let mut out = format!(
        "## Étape {n}\n\nThe **naïve** pass over `step_{n}` rebuilt everything; the café fix keeps \
         only what changed.\n\n- première item {n}\n- deuxième item {n}\n\n| clé | valeur |\n|---|---|\n"
    );
    for row in 0..spec.table_rows {
        // Writing to a String cannot fail.
        let _written = writeln!(out, "| né {n}.{row} | {row} µs |");
    }
    let code = lines(spec.code_lines, |i| {
        format!("let résultat_{i} = étape({n}, {i});")
    });
    let _written = write!(out, "\n```rust\n{code}\n```\n");
    out
}

fn finished() -> Result<TurnState, Error> {
    Ok(TurnState::Finished(TurnFinish {
        outcome: TurnOutcome::Completed,
        cut: None,
        failure_class: None,
        message: None,
        provider_detail: None,
        stop_item: None,
        effects: None,
        interrupt_reason: None,
        cleanup_incomplete: false,
        rounds: 1,
        active_ms: 1_000,
        wall_ms: 1_000,
        changes: None,
        at: at(-4)?,
    }))
}

/// Turn `n` of `spec.turns`; the last one is still running.
fn exchange(n: u32, spec: Spec) -> Result<TurnView, Error> {
    let parent = n.checked_sub(1);
    let mut entries = vec![user(n, &format!("Question {n}: où est le problème ?"), -5)?];
    if n.saturating_add(1) < spec.turns {
        let output = lines(spec.output_lines, |i| format!("test étape::{n}_{i} ... ok"));
        entries.push(tool_row(
            n,
            "run_command",
            &format!(r#"{{"command":"cargo test étape_{n}"}}"#),
            "exit code 0",
            &output,
        )?);
        let content = BlockState::Completed {
            content: text(&prose(n, spec)),
            partial: false,
        };
        entries.push(block(n, BlockKind::Text, 1, content));
        turn(n, parent, finished()?, entries)
    } else {
        entries.extend(tools::live_tools()?);
        let open = BlockState::Open(OpenBlock {
            text: OPEN_TEXT.into(),
            omitted_prefix_bytes: 0,
            last_delta_seq: 3,
            stream: StreamState::Live,
        });
        let mut children = Vec::new();
        if spec.children > 0 {
            let (script, live) = script::gather(spec.children)?;
            entries.push(TranscriptEntry::Tool(Box::new(script)));
            children = live;
        }
        entries.push(block(n, BlockKind::Text, 2, open));
        let running = TurnState::Running {
            ahead: None,
            phase: None,
            round: 1,
            since: at(-1)?,
        };
        let mut turn = turn(n, parent, running, entries)?;
        turn.live_children = children.into_iter().map(|call| (call.id, call)).collect();
        Ok(turn)
    }
}

/// The demo model with its first session's transcript replaced by a generated one.
///
/// # Errors
/// [`ErrorKind::LocalState`] if the demo content cannot be built.
pub(crate) fn stress(spec: Spec) -> Result<Model, Error> {
    let mut model = super::model()?;
    let turns = (0..spec.turns)
        .map(|n| exchange(n, spec).map(Arc::new))
        .collect::<Result<Vec<_>, _>>()?;
    let view = model
        .transcripts
        .values_mut()
        .next()
        .ok_or_else(|| gui_err!(LocalState, "demo has no transcript"))?;
    let view = Arc::make_mut(view);
    view.active_path = turns.iter().map(|turn| turn.id).collect();
    view.active_leaf = view.active_path.last().copied();
    view.turns = turns;
    view.index_approvals();
    model.prepared = Preparer::default().prepare(&model);
    Ok(model)
}
