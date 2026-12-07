use crate::prelude::*;

use std::fs;
use std::path::Path;

use client_state::view::{
    Effects, FailureClass, IntentFailure, IntentId, ItemKind, OutboxPersistence, OutboxState,
    ProvisionalItem, QueueEntry, TurnFinish, TurnOutcome,
};
use time_base::Timestamp;

use crate::{
    absolute, ago, bytes, chars, failure, failure_class, plural, queue_row_text, session_name,
    turn_ending,
};

#[test]
fn formats_offsets_across_midnight_and_uses_supplied_now() {
    let epoch = Timestamp::from_unix_millis(0).expect("the epoch");
    let later = Timestamp::from_unix_millis(120_000).expect("two minutes after the epoch");
    let offset = UtcOffset::from_hms(-5, -30, 0).expect("valid offset");
    assert_eq!(absolute(epoch, offset), "Dec 31, 1969, 18:30 UTC-05:30");
    let recent: Timestamp = "2026-12-07T22:35:00.000Z"
        .parse()
        .expect("valid modern timestamp");
    let east = UtcOffset::from_hms(2, 0, 0).expect("valid offset");
    assert_eq!(absolute(recent, east), "Dec 8, 2026, 00:35 UTC+02:00");
    assert_eq!(crate::duration(3_661_000), "1h01m01s");
    assert_eq!(ago(epoch, later), "in 2 minutes");
    assert_eq!(ago(later, epoch), "2 minutes ago");
}

#[test]
fn shares_count_and_name_fallbacks() {
    assert_eq!(plural(1, "session", "sessions"), "1 session");
    assert_eq!(plural(2, "session", "sessions"), "2 sessions");
    assert_eq!(bytes(1), "1 byte");
    assert_eq!(bytes(1_536), "1.5 KiB");
    assert_eq!(bytes(u64::MAX), "16.0 EiB");
    assert_eq!(chars(0), "0 characters");
    assert_eq!(session_name(" \n\t "), "Untitled session");
    assert_eq!(session_name("  résumé  "), "résumé");
}

#[test]
fn reply_completion_keeps_side_effects_and_cleanup() {
    let finish = TurnFinish {
        outcome: TurnOutcome::Interrupted,
        failure_class: None,
        message: None,
        provider_detail: None,
        stop_item: None,
        effects: Some(Effects::Possible),
        interrupt_reason: None,
        cleanup_incomplete: true,
        rounds: 1,
        active_ms: 0,
        wall_ms: 0,
        at: Timestamp::from_unix_millis(0).expect("the epoch"),
    };
    let ending = turn_ending(&finish, None);
    assert_eq!(ending.outcome.headline(Case::Lower), "interrupted");
    assert_eq!(
        ending.cleanup.and_then(|wording| wording.next),
        Some(NextStep::ReviewWorkspace)
    );
    assert_eq!(
        ending.effects.and_then(|wording| wording.next),
        Some(NextStep::ReviewWorkspace)
    );
}

#[test]
fn failure_wording_has_semantic_actions_and_an_unknown_case() {
    assert_eq!(
        failure(&IntentFailure::NotConnected, None).next,
        Some(NextStep::Reconnect { master: None })
    );
    assert_eq!(
        failure_class(FailureClass::ProviderAuth, None).next,
        Some(NextStep::ReplaceKey { profile: None })
    );
    assert_eq!(
        failure_class(FailureClass::Unknown(900), None).headline,
        "The master reported an unfamiliar failure"
    );
}

#[test]
fn queue_preview_falls_back_to_action_name() {
    let mut entry = ProvisionalItem {
        intent: IntentId::new(1),
        kind: Some(ItemKind::Turn),
        preview: String::from("  \t\n "),
        delivery: None,
        overrides: None,
        retry_of: None,
        state: OutboxState::Pending,
        persistence: OutboxPersistence::MemoryOnly,
    };
    assert_eq!(
        queue_row_text(&QueueEntry::Provisional(entry.clone())),
        "Message"
    );
    entry.kind = None;
    assert_eq!(
        queue_row_text(&QueueEntry::Provisional(entry.clone())),
        "Queued action"
    );
    entry.preview = String::from("first \n second");
    assert_eq!(
        queue_row_text(&QueueEntry::Provisional(entry)),
        "first second"
    );
}

#[test]
fn glossary_excludes_internal_vocabulary_from_copy() {
    scan_source(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
}

fn scan_source(directory: &Path) {
    const BANNED: &[&str] = &[
        "turn",
        "lane",
        "steer",
        "blob",
        "peer",
        "subscribed",
        "branch",
    ];
    for entry in fs::read_dir(directory).expect("source directory") {
        let path = entry.expect("source entry").path();
        if path.file_name().is_some_and(|name| name == "tests") {
            continue;
        }
        if path.is_dir() {
            scan_source(&path);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source = fs::read_to_string(&path).expect("Rust source");
            for line in source
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
            {
                for literal in line.split('"').skip(1).step_by(2) {
                    for word in literal.split(|c: char| !c.is_ascii_alphabetic()) {
                        assert!(
                            !BANNED
                                .iter()
                                .any(|banned| word.eq_ignore_ascii_case(banned)),
                            "banned wording {word} in {}",
                            path.display()
                        );
                    }
                }
            }
        }
    }
}
