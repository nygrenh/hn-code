//! Item payloads to `WorkItemDetail.payload` (S3-2 §3.5 `GetWorkItem`).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use protocol::{
    AllowRuleSpecW, AttachmentRefW, BlobRefW, CarryOutPlanItem, EditAndResendItem, ExecuteItem,
    RegenerateItem, RuleMatcher, SelectContextRootItem, SetActiveBranchItem, SetPolicyItem,
    SetTitleItem, StopItem, SummariseItem, TurnItem, TurnOverrides, WireDigest, WorkItemPayload,
};
use work_queue::{
    AllowMatcher, AllowRuleSpec, BackgroundPayload, ControlPayload, Delivery, ItemPayload,
    MessageContent, PolicyRuleChange, ProfileChoice, TimeoutChoice, TurnMessage, TurnPayload,
    WorkItem,
};

use super::{environment::environment_id, mode, plan::plan_start, tool_effect};

/// The typed payload of `item`; `None` for a value the wire cannot carry.
///
/// Stored payloads keep no blob media types or attachment sizes: those read as empty and
/// zero, and `ReadBlob` reports the size.
pub(crate) fn work_item_payload(item: &WorkItem) -> Option<WorkItemPayload> {
    let overrides = TurnOverrides {
        profile: item.overrides().profile,
        mode: item.overrides().mode.map(mode),
    };
    Some(match item.payload() {
        ItemPayload::Turn(TurnPayload::Turn(message)) => {
            let (content, attachments) = message_parts(message);
            WorkItemPayload::Turn(TurnItem {
                content,
                attachments,
                overrides,
                delivery: match item.delivery() {
                    Delivery::NextTurn => protocol::Delivery::NextTurn,
                    Delivery::Steer => protocol::Delivery::Steer,
                },
            })
        }
        ItemPayload::Turn(TurnPayload::Regenerate { turn }) => {
            WorkItemPayload::Regenerate(RegenerateItem {
                turn_id: *turn,
                overrides,
            })
        }
        ItemPayload::Turn(TurnPayload::EditAndResend { turn, message }) => {
            let (content, attachments) = message_parts(message);
            WorkItemPayload::EditAndResend(EditAndResendItem {
                turn_id: *turn,
                content,
                attachments,
                overrides,
            })
        }
        ItemPayload::Turn(TurnPayload::SetPolicy(policy)) => {
            let mut add_rules = Vec::new();
            let mut remove_rules = Vec::new();
            for change in policy.rules() {
                match change {
                    PolicyRuleChange::Add(spec) => add_rules.push(rule_spec(spec)?),
                    PolicyRuleChange::Remove(rule) => remove_rules.push(*rule),
                }
            }
            WorkItemPayload::SetPolicy(SetPolicyItem {
                mode: policy.mode().map(mode),
                default_profile: match policy.default_profile() {
                    ProfileChoice::Keep => protocol::ProfileChoice::Keep,
                    ProfileChoice::Clear => protocol::ProfileChoice::Clear,
                    ProfileChoice::Set(profile) => protocol::ProfileChoice::Set(profile),
                },
                add_rules,
                remove_rules,
                approval_timeout: match policy.approval_timeout() {
                    TimeoutChoice::Keep => protocol::TimeoutChoice::Keep,
                    TimeoutChoice::Clear => protocol::TimeoutChoice::Unlimited,
                    TimeoutChoice::Set(timeout) => protocol::TimeoutChoice::Set(
                        u32::try_from(timeout.as_millis() / 1_000).unwrap_or(u32::MAX),
                    ),
                },
            })
        }
        ItemPayload::Turn(TurnPayload::SetActiveBranch { leaf }) => {
            WorkItemPayload::SetActiveBranch(SetActiveBranchItem {
                leaf_turn_id: *leaf,
            })
        }
        ItemPayload::Turn(TurnPayload::Summarise { focus }) => {
            WorkItemPayload::Summarise(SummariseItem {
                focus: focus.as_ref().map(|focus| focus.as_str().to_owned()),
            })
        }
        ItemPayload::Turn(TurnPayload::SelectContextRoot(select)) => {
            WorkItemPayload::SelectContextRoot(SelectContextRootItem {
                turn_id: select.turn,
                context_root_id: select.root,
            })
        }
        ItemPayload::Turn(TurnPayload::CarryOutPlan(work)) => {
            WorkItemPayload::CarryOutPlan(CarryOutPlanItem {
                plan_id: work.plan,
                leaf_turn_id: work.leaf,
                start: plan_start(work.start),
                note: work.note.as_ref().map(|note| note.as_str().to_owned()),
            })
        }
        ItemPayload::Workspace(command) => WorkItemPayload::Execute(ExecuteItem {
            argv: command.argv.as_slice().to_vec(),
            cwd: command.cwd.as_str().to_owned(),
            timeout_s: command.timeout.as_millis().div_ceil(1_000),
        }),
        ItemPayload::Background(BackgroundPayload::GenerateTitle { .. }) => {
            WorkItemPayload::GenerateTitle
        }
        ItemPayload::Control(ControlPayload::Stop(scope)) => WorkItemPayload::Stop(StopItem {
            scope: match scope {
                work_queue::StopScope::RunningTurn => protocol::StopScope::RunningTurn,
                work_queue::StopScope::Item(item) => protocol::StopScope::Item(*item),
                work_queue::StopScope::Everything => protocol::StopScope::Everything,
            },
        }),
        ItemPayload::Control(ControlPayload::SetTitle(title)) => {
            WorkItemPayload::SetTitle(SetTitleItem {
                title: title.as_str().to_owned(),
            })
        }
    })
}

fn message_parts(message: &TurnMessage) -> (protocol::MessageContent, Vec<AttachmentRefW>) {
    let content = match message.content() {
        MessageContent::Inline(text) => protocol::MessageContent::Inline {
            markdown: text.as_str().to_owned(),
        },
        MessageContent::Blob {
            digest,
            preview,
            len,
            media_type,
        } => protocol::MessageContent::Blob {
            blob: BlobRefW {
                digest: WireDigest::from_bytes(digest.into_bytes()),
                size: *len,
                media_type: media_type.as_str().to_owned(),
            },
            preview: preview.as_str().to_owned(),
        },
    };
    let attachments = message
        .attachments()
        .iter()
        .map(|attachment| AttachmentRefW {
            blob: BlobRefW {
                digest: WireDigest::from_bytes(attachment.digest.into_bytes()),
                size: attachment.size,
                media_type: attachment.media_type.as_str().to_owned(),
            },
            name: attachment.name.as_str().to_owned(),
        })
        .collect();
    (content, attachments)
}

fn rule_spec(spec: &AllowRuleSpec) -> Option<AllowRuleSpecW> {
    let matcher = match &spec.matcher {
        AllowMatcher::Any => RuleMatcher::Any,
        AllowMatcher::ArgvPrefix(pattern) => RuleMatcher::ArgvPrefix(
            pattern
                .as_str()
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        ),
        AllowMatcher::PathGlob(pattern) => RuleMatcher::PathGlob(pattern.as_str().to_owned()),
    };
    Some(AllowRuleSpecW {
        tool: spec.tool.as_str().to_owned(),
        effect: tool_effect(spec.effect),
        matcher: matcher.to_open().ok()?,
        environment: spec.environment.map(environment_id),
    })
}
