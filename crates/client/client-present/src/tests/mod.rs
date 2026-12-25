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

mod choice;
mod context;
mod plan;
mod scratch;
mod summary;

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
        cut: None,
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
    use client_state::re_exports::{ApprovalId, SummaryId, TurnId};
    use client_state::view::{TurnPhase, WorkStatus};

    let mut work = WorkStatus {
        turn: TurnId::from_bytes([1; 16]),
        summary: None,
        phase: None,
        ahead: None,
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
        (TurnPhase::QueuedForModel, "Waiting for the model"),
        (TurnPhase::Stopping, "Stopping"),
        (TurnPhase::Unknown(99), "Working"),
    ] {
        work.phase = Some(phase);
        let wording = crate::work_status(work, "2 minutes ago");
        assert_eq!(wording.headline, expected);
        assert_eq!(
            wording.detail.as_deref(),
            Some("Round 2, phase observed 2 minutes ago")
        );
    }
    work.phase = Some(TurnPhase::QueuedForModel);
    work.ahead = Some(2);
    assert_eq!(
        crate::work_status(work, "now").headline,
        "Waiting for the model, 2 ahead"
    );
    assert_eq!(
        crate::working(work.phase, work.ahead, false).headline,
        "Waiting for the model, 2 ahead"
    );
    work.phase = Some(TurnPhase::Streaming);
    work.waiting_on = Some(ApprovalId::from_bytes([2; 16]));
    assert_eq!(
        crate::work_status(work, "now").headline,
        "Waiting for approval"
    );
    work.waiting_on = None;
    work.summary = Some(SummaryId::from_bytes([3; 16]));
    let summary = |work| crate::work_status(work, "now");
    assert_eq!(summary(work).headline, "Summarising earlier messages");
    work.phase = Some(TurnPhase::QueuedForModel);
    assert_eq!(
        summary(work).detail.as_deref(),
        Some("Waiting for the model, 2 ahead. Round 2, phase observed now")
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
        let detail = mode_effect(mode, None).detail.expect("detail");
        assert!(
            detail.contains("never edits files or runs commands"),
            "{detail}"
        );
    }
    let agent = mode_effect(Mode::Agent, None).detail.expect("detail");
    assert!(agent.contains("unless the permissions allow it"));
}

#[test]
fn do_the_work_describes_the_permissions_in_force() {
    use client_state::view::{Mode, Permission, SessionPermissions};

    use crate::mode_effect;

    let said = |edit, run_commands| {
        let now = SessionPermissions {
            edit,
            run_commands,
            other_rules: false,
        };
        mode_effect(Mode::Agent, Some(now))
            .detail
            .expect("detail")
            .into_owned()
    };
    let all = said(Permission::Allow, Permission::Allow);
    assert!(
        all.contains("allowed without asking") && !all.contains("asks first"),
        "{all}"
    );
    assert!(said(Permission::Allow, Permission::Ask).contains("each command asks first"));
    assert!(said(Permission::Ask, Permission::Allow).contains("each edit asks first"));
    assert!(said(Permission::Ask, Permission::Ask).contains("Each edit and command asks first"));
}

#[test]
fn a_version_mismatch_advises_the_side_that_is_older() {
    use client_state::view::MasterPhase;

    use crate::{NextStep, version_mismatch};

    let phase = |min, max| MasterPhase::VersionMismatch { min, max };
    let newer = phase(Some(u16::MAX), Some(u16::MAX));
    assert_eq!(
        version_mismatch(newer, true, None).next,
        Some(NextStep::UpdateApp)
    );
    assert_eq!(
        version_mismatch(newer, false, None).next,
        Some(NextStep::UpdateApp)
    );
    let older = phase(Some(0), Some(0));
    assert_eq!(
        version_mismatch(older, true, None).next,
        Some(NextStep::RestartMaster { master: None })
    );
    assert_eq!(
        version_mismatch(older, false, None).next,
        Some(NextStep::UpdateMaster)
    );
    let unknown = version_mismatch(phase(None, None), true, None);
    assert_eq!(unknown.next, None);
    assert_eq!(
        crate::master_phase(older, None).next,
        Some(NextStep::UpdateMaster)
    );
}

#[test]
fn every_folder_problem_says_what_is_wrong_and_what_to_do() {
    use client_state::view::FolderProblem as P;

    let all = [
        P::Missing,
        P::NotFolder,
        P::NotRepository,
        P::InsideRepository,
        P::InsideDataDir,
        P::Denied,
    ];
    let texts: Vec<_> = all.into_iter().map(crate::folder_problem).collect();
    for wording in &texts {
        assert!(wording.detail.is_some(), "{wording:?}");
    }
    let inside = crate::folder_problem(P::InsideRepository);
    assert!(inside.detail.unwrap().contains("top folder"));
    assert!(!inside.headline.contains("not a Git"));
    let mut headlines: Vec<_> = texts.iter().map(|text| text.headline.clone()).collect();
    headlines.dedup();
    assert_eq!(headlines.len(), all.len());
}

#[test]
fn a_rejected_folder_shows_the_folder_wording() {
    use client_state::view::{FolderProblem, IntentFailure, RpcCode, RpcFailure, RpcFailureDetail};

    let rejected = IntentFailure::Rejected(RpcFailure {
        code: RpcCode::InvalidRequest,
        message: String::new(),
        retry_after_ms: None,
        detail: RpcFailureDetail::Folder(FolderProblem::NotRepository),
    });
    let wording = failure(&rejected, None);
    assert_eq!(wording, crate::folder_problem(FolderProblem::NotRepository));
}

#[test]
fn local_server_wording_covers_found_key_and_none() {
    use client_state::view::{LocalModelView, LocalServerFinding};

    use crate::{NextStep, local_server, reported_context};

    let found = LocalServerFinding::Found {
        base_url: "http://127.0.0.1:1234/v1".into(),
        models: vec![LocalModelView {
            id: "m".into(),
            context_window_tokens: Some(32_768),
        }],
    };
    let text = local_server(&found);
    assert!(
        text.detail
            .unwrap()
            .contains("http://127.0.0.1:1234/v1 (1 model)")
    );
    let none = local_server(&LocalServerFinding::NoneFound);
    assert_eq!(none.next, Some(NextStep::Retry));
    assert!(none.detail.unwrap().contains("enter its address"));
    let key = local_server(&LocalServerFinding::NeedsKey {
        base_url: "http://x/v1".into(),
    });
    assert!(key.headline.contains("API key"));
    assert_eq!(reported_context(None), None);
    let detail = reported_context(Some(32_768)).unwrap().detail.unwrap();
    assert_eq!(detail, "32,768 tokens, reported by the server");
}

#[test]
fn remembering_is_offered_in_plain_words() {
    use client_state::view::{AllowRule, RuleMatcher, ToolEffect};
    for tool in ["run_command", "edit", "write", "mystery"] {
        for matcher in [
            RuleMatcher::Any,
            RuleMatcher::ArgvPrefix(vec!["cargo".into(), "test".into()]),
            RuleMatcher::PathGlob("src/a.rs".into()),
        ] {
            let text = crate::remember_label(&AllowRule {
                tool: tool.into(),
                effect: ToolEffect::RunProcess,
                matcher,
                environment: None,
            });
            assert!(!text.contains("glob") && !text.contains("argv") && !text.contains("prefix"));
        }
    }
}

#[test]
fn the_permission_chip_tells_what_the_session_really_allows() {
    use Permission::{Allow, Ask};
    use client_state::view::{Permission, SessionPermissions};
    let chip = |edit, run_commands, other_rules| {
        crate::session_permissions_chip(SessionPermissions {
            edit,
            run_commands,
            other_rules,
        })
        .headline
        .into_owned()
    };
    assert_eq!(chip(Allow, Allow, false), "Edits and commands allowed");
    assert_eq!(chip(Allow, Ask, false), "Edits allowed, commands ask");
    assert_eq!(chip(Ask, Allow, false), "Commands allowed, edits ask");
    assert_eq!(chip(Ask, Ask, true), "Some actions allowed");
    assert_eq!(chip(Ask, Ask, false), "Asks before changes");
}

#[test]
fn session_badge_names_only_states_that_matter() {
    use client_state::view::SessionStatus::*;
    assert_eq!(crate::session_badge(Running), Some("Working"));
    assert_eq!(crate::session_badge(AwaitingApproval), Some("Needs you"));
    assert_eq!(crate::session_badge(Error), Some("Failed"));
    assert_eq!(crate::session_badge(Idle), None);
    assert_eq!(crate::session_badge(Queued), None);
}

#[test]
fn every_window_source_has_plain_words() {
    use client_state::view::WindowSource;

    let words = |source| crate::window_source(source).headline(Case::Lower);
    assert_eq!(words(WindowSource::User), "set by you");
    assert_eq!(words(WindowSource::Catalogue), "from the model catalogue");
    assert_eq!(words(WindowSource::Server), "reported by the server");
    assert_eq!(words(WindowSource::Unknown(9)), "unknown source");
}

#[test]
fn a_cut_reply_says_whose_limit_it_was_and_what_to_do() {
    use client_state::re_exports::{OutputLimit, ReplyCut};
    let cut = |limit, reasoning_tokens| {
        crate::reply_cut(ReplyCut::OutputLimit {
            output_tokens: 8_192,
            reasoning_tokens,
            limit,
        })
    };
    for (wording, parts) in [
        (
            cut(OutputLimit::Profile { tokens: 8_192 }, 0),
            ["stopped after 8,192 tokens.", "profile allows 8,192"],
        ),
        (
            cut(OutputLimit::ContextWindow { tokens: 262_144 }, 100),
            ["100 of them reasoning", "window of 262,144 tokens"],
        ),
        (
            cut(OutputLimit::Provider, 8_192),
            ["all of them reasoning", "not hn-code"],
        ),
        (
            cut(OutputLimit::Unknown, 0),
            ["did not report", "send a message to continue"],
        ),
    ] {
        assert_eq!(wording.headline, "The reply reached its output limit");
        let detail = wording.detail.expect("an explanation");
        for part in parts {
            assert!(detail.contains(part), "{detail}");
        }
        assert!(wording.next.is_some());
    }
    let filtered = crate::reply_cut(ReplyCut::ContentFilter);
    assert_eq!(
        filtered.headline,
        "The provider's content filter stopped the reply"
    );
}
