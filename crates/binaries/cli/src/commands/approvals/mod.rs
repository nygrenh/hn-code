//! `hn-code approvals`, `hn-code approve`, `hn-code deny`.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::{ApprovalId, DeviceId, SessionId};
use client_state::view::{
    AllowRule, ApprovalDecision, ApprovalFilter, ApprovalSummaryView, Intent, IntentReply,
    Mutation, Q, ReadRequest,
};
use serde_json::json;

use super::{connect, unexpected};
use crate::approval::{actor_text, format_rule, parse_rule};
use crate::args::{ApprovalsArgs, ApproveArgs, DenyArgs};
use crate::client::Client;
use crate::config::Settings;
use crate::output;

/// Lists pending approvals, or with `--recent` recently resolved ones too.
///
/// # Errors
///
/// Connection and request failures.
pub(crate) async fn list(
    settings: &Settings,
    wanted: Option<&str>,
    args: ApprovalsArgs,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let read = ReadRequest::ListApprovals {
        master,
        session: args.session,
        filter: if args.recent {
            ApprovalFilter::Recent
        } else {
            ApprovalFilter::Pending
        },
        limit: args.limit,
    };
    let reply = client.request(Intent::Read(read)).await;
    let own = client.own_device(master);
    client.shutdown().await;
    let IntentReply::Approvals(approvals) = reply? else {
        return Err(unexpected());
    };
    if json {
        let rows: Vec<_> = approvals.iter().map(output::approval).collect();
        output::json_line(&json!({ "approvals": rows }))?;
    } else if approvals.is_empty() {
        output::line("no approvals")?;
    } else {
        for approval in &approvals {
            output::line(&approval_text(approval, own))?;
        }
    }
    Ok(Exit::Success)
}

fn approval_text(approval: &ApprovalSummaryView, own: Option<DeviceId>) -> String {
    let mut text = format!(
        "{}  {}  {}  {}: {}",
        approval.session.id(),
        approval.approval,
        client_present::approval_state(approval.state).headline(client_present::Case::Lower),
        approval.tool,
        approval
            .args_preview
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    );
    if approval.by.is_some() {
        text.push_str(&format!("  (by {})", actor_text(approval.by, own)));
    }
    text
}

/// Approves a tool call, optionally adding an allow-rule.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for a malformed rule, before connecting;
/// [`ErrorKind::ApprovalResolved`] when another answer, a stop, a timeout or
/// a restart resolved it first; connection and request failures.
pub(crate) async fn approve(
    settings: &Settings,
    wanted: Option<&str>,
    args: ApproveArgs,
    json: bool,
) -> Result<Exit, Error> {
    let remember = args.remember.as_deref().map(parse_rule).transpose()?;
    respond(
        settings,
        wanted,
        (args.session, args.approval),
        ApprovalDecision::Approve,
        remember,
        json,
    )
    .await
}

/// Denies a tool call with an optional reason for the model.
///
/// # Errors
///
/// As [`approve`].
pub(crate) async fn deny(
    settings: &Settings,
    wanted: Option<&str>,
    args: DenyArgs,
    json: bool,
) -> Result<Exit, Error> {
    let decision = ApprovalDecision::Deny {
        reason: args.reason,
    };
    respond(
        settings,
        wanted,
        (args.session, args.approval),
        decision,
        None,
        json,
    )
    .await
}

async fn respond(
    settings: &Settings,
    wanted: Option<&str>,
    (session, approval): (SessionId, ApprovalId),
    decision: ApprovalDecision,
    remember: Option<AllowRule>,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let result = respond_on(
        &mut client,
        master,
        (session, approval),
        decision,
        remember,
        json,
    )
    .await;
    client.shutdown().await;
    result
}

async fn respond_on(
    client: &mut Client,
    master: MasterId,
    (session, approval): (SessionId, ApprovalId),
    decision: ApprovalDecision,
    remember: Option<AllowRule>,
    json: bool,
) -> Result<Exit, Error> {
    let rule = remember.as_ref().map(format_rule);
    let respond = Mutation::RespondApproval {
        session: Q::new(master, session),
        approval,
        decision,
        remember,
    };
    let IntentReply::ApprovalResponded(responded, replayed) =
        client.request(Intent::Mutate(respond)).await?
    else {
        return Err(unexpected());
    };
    if json {
        output::json_line(&json!({
            "approval": responded.approval.to_string(),
            "outcome": responded.outcome.wire_name(),
            "by": output::actor(responded.by),
            "resolved_seq": responded.resolved_seq,
            "remember": rule,
            "replayed": output::replayed(replayed),
        }))?;
    } else {
        let mut text = format!(
            "{} {}",
            client_present::approval_outcome(responded.outcome)
                .headline(client_present::Case::Lower),
            responded.approval
        );
        if let Some(rule) = rule {
            text.push_str(&format!("; remembered {rule}"));
        }
        output::line(&text)?;
    }
    Ok(Exit::Success)
}
