//! The attention feed (S3-1 §2.9, §3.3; S3-3 §2.3, §8.6; S4 R-08): transitions derived
//! from actor index updates, their persisted detail, and the decoded feed entries.
use crate::prelude::*;

use catalog::{
    AttentionChange, AttentionDetail, AttentionEntry, AttentionState, ChangeSeq, ResolvedApproval,
    SessionIndexEntry, SessionStatus,
};
use id_base::{ApprovalId, ItemId, ProjectId, SessionId, TurnId};
use session::TurnEnd;
use session_runtime::{ApprovalNotice, TurnEndNotice};
use time_base::Timestamp;
use work_queue::{Effects, FailureClass};

/// Detail format version.
const VERSION: u8 = 1;
/// The transition announces the session's last resolution.
const RESOLVES: u8 = 1;
/// Longest tool name kept.
const MAX_TOOL: usize = 64;
/// Longest argument preview kept, the wire bound.
const MAX_PREVIEW: usize = 512;

/// What a session needs attention for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AttentionKind {
    /// Nothing; the transition announces a resolved approval.
    None,
    /// An approval waits for an answer.
    AwaitingApproval {
        /// The approval.
        approval_id: ApprovalId,
        /// Number of pending approvals.
        count: u32,
        /// The tool.
        tool: String,
        /// The arguments, at most 512 bytes.
        args_preview: String,
    },
    /// A turn completed.
    TurnFinished {
        /// The turn.
        turn_id: TurnId,
    },
    /// A turn failed.
    TurnFailed {
        /// The turn.
        turn_id: TurnId,
        /// Why.
        class: FailureClass,
    },
    /// An item was interrupted by a crash or shutdown.
    Interrupted {
        /// The item.
        item_id: ItemId,
        /// Whether effects may have happened.
        effects: Effects,
    },
}

/// One session's attention state at `seq`, as the feed and snapshots carry it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AttentionItem {
    /// The session.
    pub session_id: SessionId,
    /// Its project.
    pub project_id: ProjectId,
    /// The attention sequence, a catalog `change_seq`.
    pub seq: ChangeSeq,
    /// When the transition happened.
    pub at: Timestamp,
    /// The state.
    pub kind: AttentionKind,
    /// The approval this transition resolved, when it announces one.
    pub resolved: Option<ResolvedApproval>,
}

impl AttentionItem {
    /// Decodes a stored entry; `None` for a record whose detail this runtime cannot read.
    pub(crate) fn from_entry(entry: AttentionEntry) -> Option<Self> {
        let detail = Detail::decode(entry.record.detail.as_ref())?;
        let kind = match entry.record.state {
            AttentionState::None => AttentionKind::None,
            AttentionState::AwaitingApproval { approval_id, .. } => {
                let [tool, args_preview, count] = detail.texts()?;
                let count = count.parse::<u32>().ok().filter(|count| *count != 0)?;
                AttentionKind::AwaitingApproval {
                    approval_id,
                    count,
                    tool,
                    args_preview,
                }
            }
            AttentionState::TurnFinished { turn_id } => AttentionKind::TurnFinished { turn_id },
            AttentionState::TurnFailed { turn_id } => {
                let [class] = detail.texts()?;
                AttentionKind::TurnFailed {
                    turn_id,
                    class: class.parse().ok()?,
                }
            }
            AttentionState::Interrupted { .. } => {
                let [item, effects] = detail.fields()?;
                AttentionKind::Interrupted {
                    item_id: ItemId::from_bytes(item.try_into().ok()?),
                    effects: std::str::from_utf8(&effects).ok()?.parse().ok()?,
                }
            }
        };
        Some(Self {
            session_id: entry.session_id,
            project_id: entry.project_id,
            seq: entry.record.seq,
            at: entry.record.at,
            kind,
            resolved: if detail.resolves {
                entry.resolved
            } else {
                None
            },
        })
    }
}

/// What the catalog actor last mirrored of a session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Seen {
    status: SessionStatus,
    last_turn: Option<TurnId>,
    last_resolved: Option<ApprovalId>,
}

impl Seen {
    /// Nothing mirrored yet besides `status`.
    #[cfg(test)]
    pub(crate) const fn fresh(status: SessionStatus) -> Self {
        Self {
            status,
            last_turn: None,
            last_resolved: None,
        }
    }

    /// What a stored row says was mirrored last.
    pub(crate) fn of(entry: &SessionIndexEntry) -> Self {
        let parts = entry.parts();
        let state = parts.attention.as_ref().map(|record| record.state);
        let last_turn = state.and_then(|state| match state {
            AttentionState::TurnFinished { turn_id } | AttentionState::TurnFailed { turn_id } => {
                Some(turn_id)
            }
            AttentionState::Interrupted { turn_id } => turn_id,
            AttentionState::None | AttentionState::AwaitingApproval { .. } => None,
        });
        let last_resolved = parts.last_resolved.map(|resolved| resolved.approval_id);
        Self {
            status: parts.summary.status,
            last_turn,
            last_resolved,
        }
    }
}

/// One update's effect on a row: the attention change, the resolution and what is seen next.
#[derive(Debug)]
pub(crate) struct Transition {
    pub(crate) change: AttentionChange,
    pub(crate) resolved: Option<ResolvedApproval>,
    pub(crate) seen: Seen,
}

/// Derives the attention transition of one index update.
///
/// A new approval request, a new resolution, or a turn end not seen before is a
/// transition; a resolution moves `awaiting_approval → x` carrying `resolved`. Stops are
/// the user's own doing and draw no attention unless they resolve an approval.
pub(crate) fn transition(
    seen: Seen,
    status: SessionStatus,
    last_turn: Option<&TurnEndNotice>,
    last_approval: Option<&ApprovalNotice>,
    oldest_pending: Option<&ApprovalNotice>,
    at: Timestamp,
) -> Result<Transition, Error> {
    let turn = last_turn.filter(|notice| seen.last_turn != Some(notice.turn_id));
    let turn_state = turn.and_then(turn_end_state);
    let resolved = match last_approval {
        Some(ApprovalNotice::Resolved {
            approval_id,
            outcome,
            by,
        }) if seen.last_resolved != Some(*approval_id) => Some(ResolvedApproval {
            approval_id: *approval_id,
            outcome: approval_outcome(*outcome),
            by: crate::convert::catalog_actor(*by),
        }),
        _ => None,
    };
    let next = Seen {
        status,
        last_turn: last_turn.map(|notice| notice.turn_id).or(seen.last_turn),
        last_resolved: resolved
            .map(|resolution| resolution.approval_id)
            .or(seen.last_resolved),
    };
    let (state, detail) = if let SessionStatus::AwaitingApproval(oldest, count) = status {
        if seen.status != status || resolved.is_some() {
            let Some(ApprovalNotice::Requested {
                approval_id,
                turn_id,
                tool_name,
                args_preview,
                ..
            }) = oldest_pending
            else {
                return Err(master_runtime_err!(
                    Internal,
                    "pending approval detail is missing"
                ));
            };
            if *approval_id != oldest {
                return Err(master_runtime_err!(
                    Internal,
                    "pending approval identity mismatch"
                ));
            }
            let state = AttentionState::AwaitingApproval {
                approval_id: oldest,
                turn_id: Some(*turn_id),
            };
            let detail = Detail::texts_of(
                resolved.is_some(),
                &[
                    truncate(tool_name, MAX_TOOL),
                    truncate(args_preview, MAX_PREVIEW),
                    count.get().to_string(),
                ],
            );
            (Some(state), Some(detail))
        } else {
            (None, None)
        }
    } else if let Some((state, detail)) = turn_state {
        (
            Some(state),
            Some(if resolved.is_some() {
                detail.resolving()
            } else {
                detail
            }),
        )
    } else if resolved.is_some() {
        (Some(AttentionState::None), Some(Detail::empty(true)))
    } else {
        (None, None)
    };
    let change = match state {
        Some(state) => AttentionChange::Set {
            state,
            at,
            detail: detail.map(Detail::encode).transpose()?,
        },
        None => AttentionChange::Keep,
    };
    Ok(Transition {
        change,
        resolved,
        seen: next,
    })
}

fn turn_end_state(notice: &TurnEndNotice) -> Option<(AttentionState, Detail)> {
    Some(match &notice.end {
        TurnEnd::Completed => (
            AttentionState::TurnFinished {
                turn_id: notice.turn_id,
            },
            Detail::empty(false),
        ),
        end @ (TurnEnd::Failed { .. } | TurnEnd::CutOff { .. }) => (
            AttentionState::TurnFailed {
                turn_id: notice.turn_id,
            },
            Detail::texts_of(false, &[end.item_failure()?.as_str().to_owned()]),
        ),
        TurnEnd::Interrupted { effects, .. } => (
            AttentionState::Interrupted {
                turn_id: Some(notice.turn_id),
            },
            Detail {
                resolves: false,
                fields: vec![
                    notice.item_id.as_bytes().to_vec(),
                    effects.as_str().as_bytes().to_vec(),
                ],
            },
        ),
        TurnEnd::Stopped { .. } => return None,
    })
}

const fn approval_outcome(
    outcome: session_runtime::re_exports::ApprovalOutcome,
) -> catalog::ApprovalOutcome {
    use session_runtime::re_exports::ApprovalOutcome as Outcome;
    match outcome {
        Outcome::Approved => catalog::ApprovalOutcome::Approved,
        Outcome::Denied => catalog::ApprovalOutcome::Denied,
        Outcome::TimedOut => catalog::ApprovalOutcome::TimedOut,
        Outcome::CancelledByStop => catalog::ApprovalOutcome::CancelledByStop,
        // An outcome this build does not know ended the wait some other way.
        Outcome::Interrupted | Outcome::Unknown(_) => catalog::ApprovalOutcome::Interrupted,
    }
}

/// The longest prefix of `text` within `max` bytes, cut at a character boundary.
fn truncate(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.get(..end).unwrap_or_default().to_owned()
}

/// The runtime-owned attention detail: a version, flags, then length-prefixed fields.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Detail {
    resolves: bool,
    fields: Vec<Vec<u8>>,
}

impl Detail {
    const fn empty(resolves: bool) -> Self {
        Self {
            resolves,
            fields: Vec::new(),
        }
    }

    fn texts_of(resolves: bool, texts: &[String]) -> Self {
        Self {
            resolves,
            fields: texts.iter().map(|text| text.as_bytes().to_vec()).collect(),
        }
    }

    const fn resolving(mut self) -> Self {
        self.resolves = true;
        self
    }

    fn encode(self) -> Result<AttentionDetail, Error> {
        let mut bytes = vec![VERSION, if self.resolves { RESOLVES } else { 0 }];
        for field in self.fields {
            let len = u16::try_from(field.len()).map_err(|_long| detail_too_large())?;
            bytes.extend_from_slice(&len.to_be_bytes());
            bytes.extend_from_slice(&field);
        }
        AttentionDetail::try_from(bytes)
            .map_err(|source| Error::catalog(source, "detail too large"))
    }

    /// Reads a stored detail; an absent one is empty.
    fn decode(detail: Option<&AttentionDetail>) -> Option<Self> {
        let Some(detail) = detail else {
            return Some(Self::empty(false));
        };
        let (header, mut rest) = detail.as_bytes().split_at_checked(2)?;
        let [version, flags] = header else {
            return None;
        };
        if *version != VERSION {
            return None;
        }
        let mut fields = Vec::new();
        while !rest.is_empty() {
            let (len, tail) = rest.split_at_checked(2)?;
            let len = usize::from(u16::from_be_bytes(len.try_into().ok()?));
            let (field, tail) = tail.split_at_checked(len)?;
            fields.push(field.to_vec());
            rest = tail;
        }
        Some(Self {
            resolves: flags & RESOLVES != 0,
            fields,
        })
    }

    fn fields<const N: usize>(&self) -> Option<[Vec<u8>; N]> {
        self.fields.clone().try_into().ok()
    }

    fn texts<const N: usize>(&self) -> Option<[String; N]> {
        let fields: [Vec<u8>; N] = self.fields()?;
        let texts: Vec<String> = fields
            .into_iter()
            .map(String::from_utf8)
            .collect::<Result<_, _>>()
            .ok()?;
        texts.try_into().ok()
    }
}

fn detail_too_large() -> Error {
    master_runtime_err!(
        Invalid {
            field: "attention_detail"
        },
        "attention detail field is too large"
    )
}
