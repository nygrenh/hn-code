//! The scratch files dialog against a scripted master.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_present::ScratchShown;
use client_state::view::{
    Intent, IntentFailure, IntentReply, IntentStatus, ReadRequest, RpcFailureDetail, ScratchKind,
    ScratchProblem, SyncState,
};

use super::{Recorder, connected};
use crate::app::{App, CommandId, Message};
use crate::files::{FIRST, FilesMsg, FilesPage, Place};
use crate::tests::scratch::{Folder, failed, lay, reads, refused, settle};

fn msg(app: &mut App, message: FilesMsg) {
    drop(app.update(Message::Files(message)));
}

fn opened(place: Place) -> (App, Arc<Recorder>) {
    let (mut app, sent) = connected();
    let session = app.active.unwrap();
    msg(&mut app, FilesMsg::Open(session, place));
    (app, sent)
}

fn page(app: &App) -> &FilesPage {
    app.layers.files().expect("the dialog")
}

fn names(app: &App) -> Vec<String> {
    let Some(ScratchShown::Folder(folder)) = page(app).open.shown() else {
        panic!("a folder: {:?}", page(app));
    };
    let entries = folder.entries().iter();
    entries
        .map(|entry| entry.name.as_str().to_owned())
        .collect()
}

fn text(app: &App) -> String {
    let contents = page(app).contents().expect("a file");
    contents.text().expect("text").to_owned()
}

fn sample() -> Folder {
    Folder::default()
        .with("notes.md", "# Notes\n")
        .with("runs/one/log.txt", "ok\n")
}

#[test]
fn folders_open_and_lead_back_up() {
    let (mut app, sent) = connected();
    let session = app.active.unwrap();
    drop(app.run_command(CommandId::ScratchFiles(session)));
    let files = sample();
    files.serve(&mut app, &sent);
    assert_eq!(names(&app), ["notes.md", "runs"]);
    msg(
        &mut app,
        FilesMsg::Go("runs/one".into(), ScratchKind::Folder),
    );
    files.serve(&mut app, &sent);
    assert_eq!(names(&app), ["log.txt"]);
    msg(&mut app, FilesMsg::Up);
    files.serve(&mut app, &sent);
    assert_eq!(
        (page(&app).open.path(), names(&app)),
        ("runs", vec!["one".into()])
    );
    msg(&mut app, FilesMsg::Up);
    files.serve(&mut app, &sent);
    assert_eq!(page(&app).open.path(), "");
    drop(app.update(Message::DismissLayer));
    assert!(app.layers.files().is_none());
}

#[test]
fn answers_for_a_place_that_was_left_do_not_count() {
    let (mut app, sent) = opened(Place::Folder);
    let files = sample();
    let old = reads(&sent).remove(0);
    msg(&mut app, FilesMsg::Go("notes.md".into(), ScratchKind::File));
    settle(&mut app, old.0, files.reply(&old.1));
    assert!(page(&app).open.shown().is_none());
    files.serve(&mut app, &sent);
    assert_eq!(text(&app), "# Notes\n");
    // Another session's dialog ignores this one's answers, too.
    msg(&mut app, FilesMsg::Refresh);
    let old = reads(&sent).remove(0);
    drop(app.update(Message::DismissLayer));
    let mut others = app.model.list.sessions.iter().map(|row| row.id);
    let other = others.rfind(|id| Some(*id) != app.active).unwrap();
    msg(&mut app, FilesMsg::Open(other, Place::Folder));
    settle(&mut app, old.0, files.reply(&old.1));
    assert!(page(&app).open.shown().is_none());
    assert!(page(&app).reading.is_some());
}

#[test]
fn a_large_file_is_read_only_as_far_as_asked() {
    let (mut app, sent) = opened(Place::Plan("big.txt".into()));
    let files = Folder::default().with("big.txt", "0123456\n".repeat(128 * 1024));
    files.serve(&mut app, &sent);
    assert_eq!(text(&app).len() as u64, FIRST);
    assert!(page(&app).has_more());
    msg(&mut app, FilesMsg::More);
    files.serve(&mut app, &sent);
    assert_eq!(text(&app).len() as u64, 2 * FIRST);
    msg(&mut app, FilesMsg::More);
    files.serve(&mut app, &sent);
    assert_eq!(text(&app).len(), 1024 * 1024);
    assert!(!page(&app).has_more());
}

#[test]
fn a_file_that_changes_between_parts_is_read_again_from_its_start() {
    let (mut app, sent) = opened(Place::Plan("big.txt".into()));
    let mut files = Folder::default().with("big.txt", "old line\n".repeat(64 * 1024));
    files.serve(&mut app, &sent);
    files = files.with("big.txt", "new line\n".repeat(64 * 1024));
    files.version = 1;
    msg(&mut app, FilesMsg::More);
    files.serve(&mut app, &sent);
    assert!(!text(&app).contains("old"), "versions never mix");
}

#[test]
fn a_file_that_keeps_changing_ends_in_an_offer_to_try_again() {
    let (mut app, sent) = opened(Place::Plan("busy.txt".into()));
    let files = Folder {
        refusal: Some(refused(ScratchProblem::Changed)),
        ..Folder::default()
    };
    files.serve(&mut app, &sent);
    assert_eq!(page(&app).failure, files.refusal);
    msg(&mut app, FilesMsg::Refresh);
    Folder::default()
        .with("busy.txt", "done")
        .serve(&mut app, &sent);
    assert_eq!(
        (text(&app).as_str(), page(&app).failure.is_none()),
        ("done", true)
    );
}

#[test]
fn a_failed_refresh_keeps_what_was_read() {
    let gone = RpcFailureDetail::Scratch(ScratchProblem::Missing);
    let denied = RpcFailureDetail::Scratch(ScratchProblem::Denied);
    for detail in [gone, denied] {
        let (mut app, sent) = opened(Place::Folder);
        sample().serve(&mut app, &sent);
        msg(&mut app, FilesMsg::Refresh);
        let refusal = Some(failed(detail));
        let files = Folder {
            refusal: refusal.clone(),
            ..Folder::default()
        };
        files.serve(&mut app, &sent);
        assert_eq!(page(&app).failure, refusal);
        assert_eq!(names(&app).len(), 2);
    }
}

#[test]
fn a_dropped_answer_becomes_a_failure_and_its_late_arrival_is_ignored() {
    for lost in [Message::EventsMissed, Message::RuntimeStopped] {
        let (mut app, sent) = opened(Place::Folder);
        let old = reads(&sent).remove(0);
        drop(app.update(lost));
        assert_eq!(page(&app).failure, Some(IntentFailure::ConnectionLost));
        settle(&mut app, old.0, sample().reply(&old.1));
        assert!(page(&app).open.shown().is_none());
    }
}

#[test]
fn without_a_connection_nothing_is_sent_and_trying_again_works_later() {
    let (mut app, sent) = connected();
    let session = app.active.unwrap();
    let online = Arc::clone(&app.model);
    let mut offline = (*app.model).clone();
    for master in &mut offline.masters {
        master.max_blob_chunk = None;
    }
    app.model = Arc::new(offline);
    msg(&mut app, FilesMsg::Open(session, Place::Folder));
    assert!(reads(&sent).is_empty());
    assert_eq!(page(&app).failure, Some(IntentFailure::NotConnected));
    app.model = online;
    msg(&mut app, FilesMsg::Refresh);
    sample().serve(&mut app, &sent);
    assert_eq!(names(&app).len(), 2);
}

#[test]
fn the_end_of_a_script_reads_the_open_folder_again() {
    let (mut app, sent) = opened(Place::Folder);
    sample().serve(&mut app, &sent);
    let model = Arc::clone(&app.model);
    drop(app.update(Message::Snapshot(model)));
    assert!(reads(&sent).is_empty(), "nothing ended");
    app.layers.files_mut().unwrap().forget_scripts();
    let model = Arc::clone(&app.model);
    drop(app.update(Message::Snapshot(model)));
    sample().with("new.txt", "x").serve(&mut app, &sent);
    assert_eq!(names(&app), ["new.txt", "notes.md", "runs"]);
}

#[test]
fn a_narrower_window_lays_the_file_out_again() {
    let (mut app, sent) = opened(Place::Plan("wide.txt".into()));
    Folder::default()
        .with("wide.txt", "word ".repeat(100))
        .serve(&mut app, &sent);
    let wide = page(&app).text.as_ref().unwrap().len();
    app.viewport = iced::Size::new(400.0, 600.0);
    drop(app.update(Message::Noop));
    lay(&mut app);
    assert!(page(&app).text.as_ref().unwrap().len() > wide);
}

#[test]
fn the_files_of_an_archived_session_open_without_its_transcript() {
    let (mut app, sent) = connected();
    let model = Arc::make_mut(&mut app.model);
    let row = model.list.sessions.last_mut().unwrap();
    row.archived = true;
    let session = row.id;
    model.transcripts.remove(&session);
    drop(app.run_command(CommandId::ScratchFiles(session)));
    let asked = reads(&sent);
    assert!(matches!(
        &asked[..],
        [(_, ReadRequest::ListScratch { session: read, .. })] if *read == session
    ));
    msg(&mut app, FilesMsg::Refresh);
    sample().serve(&mut app, &sent);
    assert_eq!(names(&app).len(), 2);
}

#[test]
fn only_the_file_opened_from_a_plan_is_set_beside_it() {
    let (mut app, sent) = opened(Place::Plan("notes.md".into()));
    sample().serve(&mut app, &sent);
    assert!(page(&app).from_plan);
    msg(&mut app, FilesMsg::Refresh);
    sample().serve(&mut app, &sent);
    assert!(page(&app).from_plan, "still the same file");
    msg(&mut app, FilesMsg::Up);
    sample().serve(&mut app, &sent);
    msg(&mut app, FilesMsg::Go("notes.md".into(), ScratchKind::File));
    assert!(!page(&app).from_plan);
}

#[test]
fn a_session_that_comes_live_without_its_folder_asks_for_it_once() {
    let (mut app, sent) = connected();
    let session = app.active.unwrap();
    let mut show = |sync, root: Option<&str>| {
        let mut model = (*app.model).clone();
        let view = Arc::make_mut(model.transcripts.get_mut(&session).unwrap());
        view.sync = sync;
        view.scratch_root = root.map(Into::into);
        drop(app.update(Message::Snapshot(Arc::new(model))));
        let sent = sent.take_all_ids();
        let read = Intent::Read(ReadRequest::GetSession(session));
        sent.iter().filter(|(_, intent)| *intent == read).count()
    };
    assert_eq!(show(SyncState::Cached, None), 0);
    assert_eq!(show(SyncState::Live, None), 1);
    assert_eq!(
        show(SyncState::Live, None),
        0,
        "it may have no name to tell"
    );
    assert_eq!(show(SyncState::CatchingUp, Some("/s")), 0);
    assert_eq!(show(SyncState::Live, Some("/s")), 0);
}
