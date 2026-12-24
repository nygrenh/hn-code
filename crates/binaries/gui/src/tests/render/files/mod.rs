//! Every state of the scratch files dialog, drawn wide and narrow in both themes.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::view::{
    IntentFailure, NotFoundEntity, RpcFailureDetail, ScratchKind, ScratchName, ScratchProblem,
};

use crate::app::{App, Message};
use crate::demo::plan::{PLAN, Stage};
use crate::files::{FilesMsg, Place};
use crate::tests::live::{Recorder, connected};
use crate::tests::scratch::{Folder, entry, failed, refused};

use super::plans::{expect, expect_none, long, texts};

fn opened(place: Place, files: &Folder) -> (App, Arc<Recorder>) {
    let (mut app, sent) = connected();
    let session = app.active.unwrap();
    drop(app.update(Message::Files(FilesMsg::Open(session, place))));
    files.serve(&mut app, &sent);
    (app, sent)
}

fn sample() -> Folder {
    let script = "import csv\n\n# Read every upload of the last week.\nwith open(\"uploads.csv\") as file:\n\tfor row in csv.reader(file):\n\t\tprint(row)\n";
    let mut files = Folder::default()
        .with("notes/plan.md", "# Retry uploads\n\n1. Add a policy.\n")
        .with("notes/old/first.md", "x")
        .with("notes/summary.md", "x".repeat(5_000))
        .with("read_uploads.py", script.repeat(30))
        .with("chart.png", b"\x89PNG\r\n\x1a\n\0\0".repeat(9_000))
        .with("empty.txt", "")
        .with("bad\u{1b}[31mname\u{202e}.txt", "x")
        .with(
            "a_very_long_name_that_a_script_made_from_the_title_of_a_page_and_a_date_2026-12-24.json",
            "{}",
        );
    let odd = [
        entry(
            ScratchName::Unusable("caf\u{fffd}.txt".into()),
            ScratchKind::File,
            12,
        ),
        entry(ScratchName::Exact("outside".into()), ScratchKind::Link, 0),
        entry(ScratchName::Exact("pipe".into()), ScratchKind::Other, 0),
    ];
    files.odd = odd.map(|entry| (String::new(), entry)).into();
    files
}

#[test]
fn a_folder_lists_names_sizes_and_times_and_says_what_cannot_be_opened() {
    let (mut app, _) = opened(Place::Folder, &sample());
    let seen = texts(&mut app, "files-list");
    expect(
        &seen,
        &[
            "Scratch files",
            "notes",
            "folder, ",
            "87.9 KiB, ",
            "bad\\u{1b}[31mname\\u{202e}.txt",
            "This name cannot be opened",
            "Refresh",
        ],
    );
    let (mut app, _) = opened(Place::Plan("notes".into()), &sample());
    let seen = texts(&mut app, "files-nested");
    expect(&seen, &["notes", "old", "plan.md", "summary.md"]);
}

#[test]
fn a_text_file_shows_its_lines_and_a_plan_note() {
    let (mut app, _) = opened(Place::Plan("read_uploads.py".into()), &sample());
    let seen = texts(&mut app, "files-text");
    expect(
        &seen,
        &[
            "read_uploads.py",
            "import csv",
            "This is the current file. It may change, but the text of the plan does not.",
        ],
    );
    expect_none(&seen, &["Show more", "Showing"]);
}

#[test]
fn a_large_file_says_how_much_is_shown() {
    let line = "2026-12-24 12:00:00 uploaded a file with a long name and a long line of detail ";
    let files = Folder::default().with("log.txt", format!("{line}{line}\n").repeat(9_000));
    let (mut app, _) = opened(Place::Plan("log.txt".into()), &files);
    let seen = texts(&mut app, "files-large");
    expect(&seen, &["Showing the first 256.0 KiB of ", "Show more"]);
}

#[test]
fn a_large_folder_says_how_much_is_shown() {
    let files = (0..600).fold(Folder::default(), |files, n| {
        files.with(&format!("part-{n:04}.txt"), "x")
    });
    let (mut app, sent) = opened(Place::Folder, &files);
    let seen = texts(&mut app, "files-pages");
    expect(&seen, &["Showing the first 512 entries", "Show more"]);
    drop(app.update(Message::Files(FilesMsg::More)));
    files.serve(&mut app, &sent);
    let seen = texts(&mut app, "files-pages-all");
    expect_none(&seen, &["Showing", "Show more"]);
}

#[test]
fn files_without_text_and_empty_places_say_so() {
    let (mut app, _) = opened(Place::Plan("chart.png".into()), &sample());
    let seen = texts(&mut app, "files-binary");
    expect(&seen, &["This file is not text. Its size is 87.9 KiB."]);
    let (mut app, _) = opened(Place::Plan("empty.txt".into()), &sample());
    expect(
        &texts(&mut app, "files-empty-file"),
        &["This file is empty"],
    );
    let (mut app, _) = opened(Place::Folder, &Folder::default());
    expect(&texts(&mut app, "files-empty"), &["No scratch files yet"]);
}

#[test]
fn every_failure_has_its_reason_and_a_way_to_try_again() {
    let session = failed(RpcFailureDetail::NotFound(NotFoundEntity::Session));
    let cases = [
        (
            "missing",
            refused(ScratchProblem::Missing),
            "The file no longer exists",
        ),
        (
            "changed",
            refused(ScratchProblem::Changed),
            "The file keeps changing",
        ),
        (
            "denied",
            refused(ScratchProblem::Denied),
            "hn-code is not allowed to read this",
        ),
        ("deleted", session, "The session no longer exists"),
        ("offline", IntentFailure::NotConnected, "onnect"),
    ];
    for (name, failure, said) in cases {
        let files = Folder {
            refusal: Some(failure),
            ..Folder::default()
        };
        let (mut app, _) = opened(Place::Plan("notes.md".into()), &files);
        let seen = texts(&mut app, &format!("files-failed-{name}"));
        expect(&seen, &[said, "Try again"]);
        expect_none(&seen, &["Below is what was read before."]);
    }
    let (mut app, sent) = opened(Place::Folder, &sample());
    drop(app.update(Message::Files(FilesMsg::Refresh)));
    let lost = Folder {
        refusal: Some(IntentFailure::ConnectionLost),
        ..Folder::default()
    };
    lost.serve(&mut app, &sent);
    let seen = texts(&mut app, "files-failed-old");
    expect(&seen, &["Below is what was read before.", "chart.png"]);
}

#[test]
fn an_unanswered_read_says_that_it_runs() {
    let (mut app, _) = connected();
    let session = app.active.unwrap();
    drop(app.update(Message::Files(FilesMsg::Open(session, Place::Folder))));
    expect(&texts(&mut app, "files-reading"), &["Reading…"]);
}

#[test]
fn a_plan_offers_the_files_it_names_and_always_the_folder() {
    let body = format!("{PLAN}\n\nDetails are in `$HN_CODE_SCRATCH/notes/plan.md`.\n");
    let seen = texts(&mut long(Stage::Waiting, &body), "files-plan");
    expect(
        &seen,
        &[
            "Open notes/plan.md",
            "Scratch files",
            "They may have changed since it was written.",
        ],
    );
    let seen = texts(&mut long(Stage::Waiting, PLAN), "files-plan-none");
    expect(&seen, &["Scratch files"]);
    expect_none(&seen, &["They may have changed"]);
}
