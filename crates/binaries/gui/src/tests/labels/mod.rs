//! Mode names and session labels that tell twins apart.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::Mode;

use crate::labels::{mode_name, session_label};

#[test]
fn modes_use_the_cli_names() {
    assert_eq!(mode_name(Mode::Agent), "Do the work");
    assert_eq!(mode_name(Mode::Plan), "Plan first");
    assert_eq!(mode_name(Mode::Ask), "Answer questions");
}

#[test]
fn untitled_and_equal_titles_are_told_apart() {
    let mut model = crate::demo::model().unwrap();
    let mut first = model.list.sessions[0].clone();
    first.title = String::new();
    let mut second = first.clone();
    second.id = client_state::view::Q::new(
        first.id.master(),
        client_state::re_exports::SessionId::from_bytes([0x61; 16]),
    );
    model.list.sessions = vec![first.clone(), second.clone()];
    model.label_sessions(client_present::re_exports::UtcOffset::UTC);
    let a = session_label(&model, &first, false);
    let b = session_label(&model, &second, true);
    assert!(a.starts_with("Untitled session · started "), "{a}");
    assert!(b.starts_with("Untitled session"), "{b}");
    model.list.sessions = vec![first.clone()];
    model.label_sessions(client_present::re_exports::UtcOffset::UTC);
    assert_eq!(session_label(&model, &first, true), "Untitled session");
    first.title = "Fix it".into();
    model.list.sessions = vec![first.clone()];
    model.label_sessions(client_present::re_exports::UtcOffset::UTC);
    assert_eq!(session_label(&model, &first, false), "Fix it");
}
