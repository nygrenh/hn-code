//! The global badge counts waiting approvals across masters and opens the list.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{ApprovalId, MasterId, ProjectId, SessionId, Timestamp, TurnId};
use client_state::view::{
    AttentionEntry, AttentionState, AttentionView, ConnectionView, MasterPhase, Q, SessionListView,
    ViewSource,
};

use crate::app::{App, Message};
use crate::approvals::{badge_text, count};
use crate::dock::Pane;
use crate::model::{MasterPart, Model};
use crate::persist::UiState;

fn entry(master: u8, n: u8, state: AttentionState) -> AttentionEntry {
    AttentionEntry {
        session: Q::new(
            MasterId::from_bytes([master; 32]),
            SessionId::from_bytes([n; 16]),
        ),
        project: ProjectId::from_bytes([0; 16]),
        seq: u64::from(n),
        at: Timestamp::from_unix_millis(i64::from(n) * 1000).unwrap(),
        state,
        resolved: None,
    }
}

fn awaiting(master: u8, n: u8) -> AttentionEntry {
    let state = AttentionState::AwaitingApproval {
        approval: ApprovalId::from_bytes([n; 16]),
        tool: "run_command".into(),
        args_preview: "{}".into(),
        count: 1,
    };
    entry(master, n, state)
}

fn part(master: u8, entries: Vec<AttentionEntry>) -> MasterPart {
    MasterPart {
        label: Some(format!("m{master}")),
        connection: ConnectionView {
            master: MasterId::from_bytes([master; 32]),
            label: String::new(),
            master_name: None,
            phase: MasterPhase::Ready,
            device: None,
            capabilities: vec![],
            max_blob_chunk: None,
        },
        list: Arc::new(SessionListView {
            loaded: true,
            source: ViewSource::Master,
            ..SessionListView::default()
        }),
        attention: Arc::new(AttentionView {
            entries,
            loaded: true,
            followed: true,
        }),
    }
}

#[test]
fn badge_counts_waiting_approvals_of_every_master_and_nothing_else() {
    let finished = AttentionState::TurnFinished {
        turn: TurnId::from_bytes([9; 16]),
    };
    let model = Model::merge(
        vec![
            part(1, vec![awaiting(1, 1), entry(1, 2, finished)]),
            part(2, vec![awaiting(2, 3), awaiting(2, 4)]),
        ],
        |_| None,
    );
    assert_eq!(count(&model), 3);
    let order: Vec<u64> = model.attention.entries.iter().map(|e| e.seq).collect();
    assert_eq!(order, vec![4, 3, 2, 1], "newest first across masters");
    assert_eq!(badge_text(3), "3 approvals");
    assert_eq!(badge_text(1), "1 approval");
    assert_eq!(count(&Model::merge(vec![part(1, vec![])], |_| None)), 0);
}

#[test]
fn badge_opens_the_approvals_list() {
    let model = Model::merge(vec![part(1, vec![awaiting(1, 1)]), part(2, vec![])], |_| {
        None
    });
    let mut app = App::new(model, UiState::default(), true, None);
    drop(app.view());
    drop(app.update(Message::FocusPane(Pane::Activity)));
    assert!(app.workbench.is_visible(Pane::Activity));
    assert_eq!(app.workbench.active(), Pane::Activity);
    drop(app.view());
}
