//! Merging masters' snapshots, phase names and the shared registry file.
use crate::prelude::*;

use std::collections::HashMap;
use std::sync::Arc;

use client_state::re_exports::{MasterId, SessionId, Timestamp};
use client_state::view::{
    AttentionView, ConnectionView, MasterPhase, Q, SessionListView, SessionRow,
};

use crate::live::registry::FileRegistry;
use crate::model::{MasterPart, Model, phase_text};

fn part(master: u8, label: &str, rows: Vec<SessionRow>) -> MasterPart {
    MasterPart {
        connection: ConnectionView {
            master: MasterId::from_bytes([master; 32]),
            label: label.into(),
            master_name: Some(format!("host-{master}")),
            phase: MasterPhase::Ready,
            device: None,
            capabilities: vec![],
        },
        list: Arc::new(SessionListView {
            projects: vec![],
            sessions: rows,
            loaded: true,
        }),
        attention: Arc::new(AttentionView::default()),
    }
}

fn row(template: &SessionRow, master: u8, n: u8, minute: i64) -> SessionRow {
    let mut row = template.clone();
    let mut bytes = [0; 16];
    bytes[15] = n;
    row.id = Q::new(
        MasterId::from_bytes([master; 32]),
        SessionId::from_bytes(bytes),
    );
    row.last_activity = Timestamp::from_unix_millis(minute * 60_000).unwrap();
    row
}

#[test]
fn merge_orders_sessions_by_activity_across_masters_and_keeps_only_listed_transcripts() {
    let demo = crate::demo::model().unwrap();
    let template = demo.list.sessions[0].clone();
    let (a1, b1, a2) = (
        row(&template, 1, 1, 10),
        row(&template, 2, 1, 30),
        row(&template, 1, 2, 20),
    );
    let transcript = demo.transcripts.values().next().cloned().unwrap();
    let mut opened = HashMap::new();
    opened.insert(b1.id, Arc::clone(&transcript));
    opened.insert(
        Q::new(MasterId::from_bytes([3; 32]), *b1.id.id()),
        transcript,
    );
    let model = Model::merge(
        vec![
            part(2, "", vec![b1.clone()]),
            part(1, "laptop", vec![a1.clone(), a2.clone()]),
        ],
        |id| opened.get(&id).cloned(),
    );
    let order: Vec<_> = model.list.sessions.iter().map(|r| r.id).collect();
    assert_eq!(order, vec![b1.id, a2.id, a1.id]);
    let labels: Vec<_> = model.masters.iter().map(|m| m.label.as_str()).collect();
    assert_eq!(
        labels,
        vec!["host-2", "laptop"],
        "empty labels fall back to the master's name"
    );
    assert_eq!(model.transcripts.len(), 1);
    assert!(model.transcript(b1.id).is_some());
    assert!(model.list.loaded);
}

#[test]
fn merge_is_not_loaded_until_every_master_is() {
    let mut waiting = part(1, "a", vec![]);
    waiting.list = Arc::new(SessionListView::default());
    let model = Model::merge(vec![waiting, part(2, "b", vec![])], |_| None);
    assert!(!model.list.loaded);
}

#[test]
fn phases_have_short_names() {
    assert_eq!(phase_text(MasterPhase::Ready), "connected");
    assert_eq!(phase_text(MasterPhase::PairingRequired), "needs pairing");
    assert_eq!(phase_text(MasterPhase::Handshaking), "connecting");
    assert_eq!(phase_text(MasterPhase::WrongMaster), "wrong master key");
}

#[test]
fn registry_reads_the_cli_format() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("masters.json");
    let key = "ab".repeat(32);
    let document = format!(
        r#"{{"format":"tau-cli-registry-1","masters":[{{"key":"{key}","label":"desk","endpoints":["ws://127.0.0.1:7700"],"auto_connect":true}}]}}"#
    );
    std::fs::write(&path, document).unwrap();
    let entries = FileRegistry::new(path).entries().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].label(), "desk");
    assert!(entries[0].auto_connect());
}

#[test]
fn registry_missing_file_is_empty_and_corrupt_file_is_a_local_store_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("masters.json");
    assert!(
        FileRegistry::new(path.clone())
            .entries()
            .unwrap()
            .is_empty()
    );
    std::fs::write(&path, r#"{"format":"tau-cli-registry-0","masters":[]}"#).unwrap();
    let error = FileRegistry::new(path).entries().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::LocalStore);
}
