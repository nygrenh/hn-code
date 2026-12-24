//! The fake master's answers to lifecycle, queue and history requests.
//!
//! The queued item `ITEM` is at `REVISION`; an edit against another revision
//! fails like a lost race. `BUSY` cannot be archived, and retrying `ITEM`
//! (still queued) is refused.

use client_state::re_exports::{ItemId, RuleId, SessionId};
use protocol::{
    AllowRuleW, Archived, ClientBody, Corr, ErrorDetail, ItemKind, LaneKind, Mode, Page,
    PreconditionCurrent, QueueItemEdited, QueuePage, Replayed, RuleMatcher, ServerBody,
    SessionDeleted, SessionDetail, SessionPage, SessionPolicyW, SessionStatus, SessionUpdated,
    SubId, ToolEffect, WireError, WorkItemSummary,
};

use crate::fake::{Reply, Seen, Shared};
use crate::script::{ITEM, item, session};

/// The revision `ListQueue` reports for `ITEM`.
pub(crate) const REVISION: u32 = 2;
/// A session with queued work: archiving it fails.
pub(crate) const BUSY: SessionId = SessionId::from_bytes([9; 16]);
/// The allow-rule `GetSession` reports.
pub(crate) const RULE: RuleId = RuleId::from_bytes([50; 16]);
/// The item a successful retry creates.
pub(crate) const RETRIED: ItemId = ItemId::from_bytes([24; 16]);

pub(crate) fn precondition(current: &PreconditionCurrent, message: &str) -> ServerBody {
    let detail = ErrorDetail::PreconditionFailed {
        current: current.to_open().unwrap(),
    };
    ServerBody::WireError(WireError::new(&detail, message, None).unwrap())
}

fn queued() -> WorkItemSummary {
    let mut queued = item();
    queued.revision = REVISION;
    queued
}

fn edited(change: impl FnOnce(&mut WorkItemSummary)) -> ServerBody {
    let mut edited = queued();
    edited.revision = REVISION + 1;
    change(&mut edited);
    ServerBody::QueueItemEdited(QueueItemEdited {
        item: edited,
        queue_change_seq: 5,
        replayed: Replayed::No,
    })
}

fn enqueued(kind: ItemKind, lane: LaneKind, id: ItemId) -> ServerBody {
    let mut new = item();
    new.item_id = id;
    new.kind = kind;
    new.lane.kind = lane;
    ServerBody::Enqueued(protocol::Enqueued {
        item: new,
        queue_change_seq: 6,
        replayed: Replayed::No,
    })
}

/// A stale revision, or `None` when `expected` is current.
fn stale(expected: u32) -> Option<ServerBody> {
    (expected != REVISION).then(|| {
        precondition(
            &PreconditionCurrent::Revision(REVISION),
            "item revision changed",
        )
    })
}

/// The answer to `body`, or `None` when this module does not handle it.
pub(crate) fn respond(shared: &Shared, corr: Corr, body: &ClientBody) -> Option<Vec<Reply>> {
    let seen = |what: Seen| shared.seen.lock().unwrap().push(what);
    let answer = match body {
        ClientBody::RenameSession(rename) => {
            seen(Seen::Rename(rename.title.clone()));
            let mut row = session();
            row.title.clone_from(&rename.title);
            updated(row)
        }
        ClientBody::ArchiveSession(archive) => {
            seen(Seen::Archive);
            if archive.session_id == BUSY {
                precondition(
                    &PreconditionCurrent::SessionBusy(SessionStatus::QUEUED),
                    "session has queued work",
                )
            } else {
                let mut row = session();
                row.flags.archived = Archived::Yes;
                updated(row)
            }
        }
        ClientBody::UnarchiveSession(_) => {
            seen(Seen::Unarchive);
            updated(session())
        }
        ClientBody::DeleteSession(delete) => {
            seen(Seen::Delete);
            ServerBody::SessionDeleted(SessionDeleted {
                session_id: delete.session_id,
                replayed: Replayed::No,
            })
        }
        ClientBody::SearchSessions(search) => {
            seen(Seen::Search(search.query.clone()));
            let sessions = if session().title.contains(&search.query) {
                vec![session()]
            } else {
                Vec::new()
            };
            ServerBody::SessionPage(SessionPage {
                sessions,
                next: None,
            })
        }
        ClientBody::GetSession(_) => ServerBody::SessionDetail(SessionDetail {
            context: None,
            scratch_root: None,
            session: session(),
            head_hash: None,
            active_leaf: None,
            policy: SessionPolicyW {
                mode: Mode::PLAN,
                default_profile: None,
                allow_rules: vec![AllowRuleW {
                    rule_id: RULE,
                    tool: String::from("run_command"),
                    effect: ToolEffect::RUN_PROCESS,
                    matcher: RuleMatcher::ArgvPrefix(vec![String::from("cargo")])
                        .to_open()
                        .unwrap(),
                    environment: None,
                }],
                approval_timeout_s: Some(600),
                as_of_seq: 6,
            },
        }),
        ClientBody::ListQueue(_) => ServerBody::QueuePage(QueuePage {
            items: vec![queued()],
            queue_change_seq: 4,
            page: Page::Last,
        }),
        ClientBody::MoveQueueItem(moved) => {
            seen(Seen::Move {
                expected: moved.expected_revision,
            });
            stale(moved.expected_revision).unwrap_or_else(|| edited(|_| {}))
        }
        ClientBody::ReplaceQueueItem(replace) => {
            seen(Seen::Replace {
                expected: replace.expected_revision,
            });
            stale(replace.expected_revision).unwrap_or_else(|| edited(|_| {}))
        }
        ClientBody::SetQueueItemOptions(options) => {
            let steer = options.delivery == Some(protocol::Delivery::Steer);
            seen(Seen::Options {
                expected: options.expected_revision,
                steer,
            });
            stale(options.expected_revision)
                .unwrap_or_else(|| edited(|item| item.delivery = options.delivery))
        }
        ClientBody::CancelQueueItem(cancel) => {
            seen(Seen::Cancel {
                expected: cancel.expected_revision,
            });
            cancel
                .expected_revision
                .and_then(stale)
                .unwrap_or_else(|| edited(|item| item.state.state = protocol::ItemState::CANCELLED))
        }
        ClientBody::EnqueueRegenerate(regenerate) => {
            seen(Seen::Regenerate(regenerate.item.turn_id));
            enqueued(ItemKind::REGENERATE, LaneKind::TURN, RETRIED)
        }
        ClientBody::EnqueueEditAndResend(edit) => {
            seen(Seen::EditResend(edit.item.turn_id));
            enqueued(ItemKind::EDIT_AND_RESEND, LaneKind::TURN, RETRIED)
        }
        ClientBody::EnqueueRetry(retry) => {
            seen(Seen::Retry(retry.item_id));
            if retry.item_id == ITEM {
                let state = queued().state;
                precondition(
                    &PreconditionCurrent::ItemState(state),
                    "item is not retryable",
                )
            } else {
                enqueued(ItemKind::TURN, LaneKind::TURN, RETRIED)
            }
        }
        ClientBody::EnqueueSetActiveBranch(switch) => {
            seen(Seen::SetBranch(switch.item.leaf_turn_id));
            enqueued(ItemKind::SET_ACTIVE_BRANCH, LaneKind::TURN, RETRIED)
        }
        ClientBody::EnqueueSetPolicy(policy) => {
            seen(Seen::SetPolicy {
                add: policy.item.add_rules.len(),
                remove: policy.item.remove_rules.len(),
            });
            let bound = policy.item.add_rules.iter().map(|rule| rule.environment);
            shared.bound_rules.lock().unwrap().extend(bound);
            enqueued(ItemKind::SET_POLICY, LaneKind::TURN, RETRIED)
        }
        ClientBody::EnqueueGenerateTitle(_) => {
            seen(Seen::Title);
            enqueued(ItemKind::GENERATE_TITLE, LaneKind::BACKGROUND, RETRIED)
        }
        _ => return None,
    };
    Some(vec![(corr, SubId(0), answer)])
}

fn updated(row: protocol::SessionSummary) -> ServerBody {
    ServerBody::SessionUpdated(SessionUpdated {
        session: row,
        replayed: Replayed::No,
    })
}
