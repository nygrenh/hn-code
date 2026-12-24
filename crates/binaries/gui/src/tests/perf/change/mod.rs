//! The work a waiting write's diff costs, however large the diff is.
use crate::prelude::*;

use std::sync::Arc;

use client_state::view::{FileChange, TranscriptEntry};

use super::work::SMALL;
use super::{Rig, WIDTH, Work};
use crate::app::{CommandId, Message};
use crate::approvals::Key;
use crate::conversation::keys::{RowId, RowKey};
use crate::conversation::tool::PREVIEW_ROWS;

/// The rig with a waiting write that adds `lines` lines, on screen.
fn writing(lines: u32) -> (Rig, RowKey) {
    let mut rig = Rig::new(SMALL);
    let body: String = (0..lines).map(|n| format!("+étape {n}\n")).collect();
    let text = format!("--- a/a.txt\n+++ b/a.txt\n@@ -1,0 +1,{lines} @@\n{body}");
    let diff = crate::demo::stored("a.txt", FileChange::Modified, &text, (lines, 0));
    let session = rig.app.active.expect("stress session");
    let mut found = None;
    let view = Arc::make_mut(&mut rig.app.model)
        .transcripts
        .get_mut(&session)
        .expect("stress transcript");
    let view = Arc::make_mut(view);
    for turn in &mut view.turns {
        for entry in &mut Arc::make_mut(turn).entries {
            if let TranscriptEntry::Tool(call) = entry
                && let Some(approval) = &mut call.approval
            {
                approval.proposed_diff = Some(diff.clone());
                found = Some((call.id, approval.id));
            }
        }
    }
    view.index_approvals();
    let (call, approval) = found.expect("a waiting write");
    let key: Key = (session, approval);
    rig.app.approvals.show_sample(key, &diff, &text);
    let row = RowKey {
        session,
        row: RowId::ToolMore(call),
    };
    let task = rig.app.run_command(CommandId::NextApproval);
    rig.show(WIDTH, |harness| {
        super::frame(harness, &[]);
        harness.apply(task);
        super::frame(harness, &[]);
    });
    (rig, row)
}

#[test]
fn a_large_diff_costs_a_card_no_more_than_a_small_one() {
    let [small, large] = [100, 60_000].map(|lines| {
        let (mut rig, _) = writing(lines);
        let work: Work = rig.rebuild(WIDTH);
        assert_eq!(work.shaped, Vec::<String>::new(), "nothing new to shape");
        (work.counts.approval_cards, work.counts.diff_rows)
    });
    assert_eq!(small, large);
    assert_eq!(large, (1, PREVIEW_ROWS as u64));
}

#[test]
fn an_opened_diff_stays_bounded() {
    let (mut rig, row) = writing(60_000);
    rig.update(Message::ToggleRow(row));
    let rows = rig.rebuild(WIDTH).counts.diff_rows;
    assert_eq!(rows, crate::approvals::MAX_ROWS as u64);
}
