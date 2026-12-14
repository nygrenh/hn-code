//! Merging masters' snapshots, labels, phase names and the cached marker.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::HashMap;
use std::sync::Arc;

use client_state::re_exports::{MasterId, SessionId, Timestamp};
use client_state::view::{
    AttentionView, ConnectionView, MasterPhase, Q, SessionListView, SessionRow, ViewSource,
};

use crate::model::{MasterPart, Model, phase_text};

fn part(master: u8, label: &str, rows: Vec<SessionRow>) -> MasterPart {
    MasterPart {
        label: None,
        connection: ConnectionView {
            master: MasterId::from_bytes([master; 32]),
            label: label.into(),
            master_name: Some(format!("host-{master}")),
            phase: MasterPhase::Ready,
            device: None,
            capabilities: vec![],
            max_blob_chunk: None,
        },
        list: Arc::new(SessionListView {
            projects: vec![],
            sessions: rows,
            loaded: true,
            source: ViewSource::Master,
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
    assert_eq!(phase_text(MasterPhase::PairingRequired), "pairing required");
    assert_eq!(
        phase_text(MasterPhase::Handshaking),
        "securing the connection"
    );
    assert_eq!(
        phase_text(MasterPhase::WrongMaster),
        "master identity does not match"
    );
}

#[test]
fn registry_labels_win_over_connection_labels_and_master_names() {
    let mut desk = part(1, "connection label", vec![]);
    desk.label = Some(String::from("desk"));
    let mut unnamed = part(2, "", vec![]);
    unnamed.label = Some(String::new());
    let model = Model::merge(vec![desk, unnamed], |_| None);
    let labels: Vec<_> = model.masters.iter().map(|m| m.label.as_str()).collect();
    assert_eq!(labels, vec!["desk", "host-2"]);
}

#[test]
fn an_offline_master_with_cached_rows_says_so_until_it_is_ready() {
    let mut offline = part(1, "desk", vec![]);
    offline.connection.phase = MasterPhase::Disconnected;
    offline.list = Arc::new(SessionListView {
        loaded: true,
        source: ViewSource::Cache,
        ..SessionListView::default()
    });
    let mut catching_up = offline.clone();
    catching_up.connection.master = MasterId::from_bytes([2; 32]);
    catching_up.connection.label = String::from("lab");
    catching_up.connection.phase = MasterPhase::Ready;
    let model = Model::merge(vec![offline, catching_up, part(3, "live", vec![])], |_| {
        None
    });
    let status: Vec<_> = model
        .masters
        .iter()
        .map(|m| (m.label.as_str(), m.cached, crate::model::master_status(m)))
        .collect();
    assert_eq!(
        status,
        vec![
            ("desk", true, "offline · cached".into()),
            ("lab", true, "connected".into()),
            ("live", false, "connected".into()),
        ]
    );
    assert!(model.list.loaded, "cached rows count as loaded");
}

#[test]
fn new_output_scrolls_to_the_end_only_while_following() {
    let (mut app, _recorder) = super::connected();
    // The switch positions the list itself until its first frame.
    app.restore = false;
    let model = std::sync::Arc::clone(&app.model);
    let followed = app.update(crate::app::Message::Snapshot(std::sync::Arc::clone(&model)));
    assert_eq!(followed.units(), 1);
    drop(app.update(crate::app::Message::ChatScrolled(100.0, 400.0)));
    drop(app.update(crate::app::Message::ChatScrolled(20.0, 400.0)));
    assert!(!app.follow);
    assert_eq!(app.update(crate::app::Message::Snapshot(model)).units(), 0);
}
