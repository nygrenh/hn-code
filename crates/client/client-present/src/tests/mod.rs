use crate::prelude::*;

use std::fs;
use std::path::Path;

use client_state::view::{
    Effects, FailureClass, IntentFailure, IntentId, ItemKind, LocalModelListStatus,
    OutboxPersistence, OutboxState, ProvisionalItem, QueueEntry, TurnFinish, TurnOutcome,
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
        changes: None,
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
fn local_model_check_status_uses_plain_headlines() {
    assert_eq!(
        crate::local_model_list_status(LocalModelListStatus::AuthenticationFailed)
            .headline(Case::Sentence),
        "Authentication rejected"
    );
    assert_eq!(
        crate::local_model_list_status(LocalModelListStatus::Unsupported).headline(Case::Sentence),
        "Model listing is unsupported"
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

#[test]
fn live_response_words_every_phase_and_uses_actual_pending_approval() {
    use client_state::re_exports::{ApprovalId, TurnId};
    use client_state::view::{TurnPhase, WorkStatus};

    let mut work = WorkStatus {
        turn: TurnId::from_bytes([1; 16]),
        phase: None,
        round: 0,
        since: Timestamp::UNIX_EPOCH,
        waiting_on: None,
    };
    let initial = crate::work_status(work, "just now");
    assert_eq!(initial.headline, "Working");
    assert_eq!(
        initial.detail.as_deref(),
        Some("Response recorded just now")
    );
    work.round = 2;
    for (phase, expected) in [
        (TurnPhase::WaitingForModel, "Waiting for the model"),
        (TurnPhase::Streaming, "Writing a response"),
        (TurnPhase::RunningTool, "Using a tool"),
        (TurnPhase::AwaitingApproval, "Waiting for approval"),
        (TurnPhase::WaitingForWorkspace, "Waiting for the workspace"),
        (
            TurnPhase::WaitingForResource,
            "Waiting for a shared resource",
        ),
        (TurnPhase::Stopping, "Stopping"),
        (TurnPhase::Unknown(99), "Working"),
    ] {
        work.phase = Some(phase);
        let wording = crate::work_status(work, "2 minutes ago");
        assert_eq!(wording.headline, expected);
        assert_eq!(
            wording.detail.as_deref(),
            Some("Round 2 · Phase observed 2 minutes ago")
        );
    }
    work.phase = Some(TurnPhase::Streaming);
    work.waiting_on = Some(ApprovalId::from_bytes([2; 16]));
    assert_eq!(
        crate::work_status(work, "now").headline,
        "Waiting for approval"
    );
}

#[test]
fn durations_keep_subsecond_and_transition_precision() {
    assert_eq!(crate::duration(799), "799ms");
    assert_eq!(crate::duration(59_900), "59.9s");
    assert_eq!(crate::duration(60_000), "1m00s");
    assert_eq!(crate::duration(3_600_000), "1h00m00s");
}

#[test]
fn closing_names_what_would_be_lost_without_internal_words() {
    use crate::{CloseLead, Unsaved, unsaved_changes};
    let unsaved = Unsaved {
        memory_only: 1,
        awaiting_write: 2,
        ..Unsaved::default()
    };
    let text = unsaved_changes(unsaved, CloseLead::Plain);
    assert_eq!(
        text,
        "3 changes would be lost if you close now: 1 only in this window, 2 still being saved."
    );
    for lead in [CloseLead::SaveFailed, CloseLead::CheckFailed] {
        let text = unsaved_changes(unsaved, lead);
        for word in ["unconfirmed", "memory only", "outbox"] {
            assert!(!text.contains(word), "{text}");
        }
    }
}

#[test]
fn permission_wording_says_commands_are_not_sandboxed_and_never_mentions_the_web() {
    use client_state::view::{Mode, Permission, SessionDefaults};

    use crate::{Action, commands_not_sandboxed, defaults_scope, defaults_summary, permission};

    let allowing = SessionDefaults {
        mode: Mode::Agent,
        default_profile: None,
        edit: Permission::Allow,
        run_commands: Permission::Allow,
    };
    let run = permission(Action::RunCommands, Permission::Allow);
    assert!(
        run.detail
            .as_deref()
            .is_some_and(|text| text.contains("not sandbox"))
    );
    assert!(commands_not_sandboxed().headline.contains("not sandboxed"));
    let mut texts = vec![defaults_scope()];
    texts.extend(defaults_summary(&allowing));
    texts.push(permission(Action::Edit, Permission::Ask));
    texts.push(permission(Action::RunCommands, Permission::Ask));
    for wording in texts {
        let all = format!(
            "{} {}",
            wording.headline,
            wording.detail.as_deref().unwrap_or_default()
        )
        .to_lowercase();
        assert!(
            !all.contains("network") && !all.contains("web") && !all.contains("internet"),
            "{all}"
        );
    }
}

#[test]
fn only_do_the_work_consults_the_permissions() {
    use client_state::view::Mode;

    use crate::mode_effect;

    for mode in [Mode::Ask, Mode::Plan] {
        let detail = mode_effect(mode).detail.expect("detail");
        assert!(
            detail.contains("never edits files or runs commands"),
            "{detail}"
        );
    }
    let agent = mode_effect(Mode::Agent).detail.expect("detail");
    assert!(agent.contains("unless the permissions allow it"));
}
