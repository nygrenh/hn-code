//! `hn-code approvals`, `hn-code approve`, `hn-code deny`.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::{ApprovalId, DeviceId, EnvironmentIdentity, SessionId};
use client_state::view::{
    AllowRule, ApprovalDecision, ApprovalFilter, ApprovalSummaryView, BlobText, BlobTextStep,
    DiffSummaryView, Intent, IntentReply, Mutation, Q, ReadRequest, ToolArgsOf, ToolArgsText,
    ToolEffect,
};
use serde_json::json;

use super::{connect, unexpected};
use crate::approval::{actor_text, format_rule, parse_rule};
use crate::args::{ApprovalsArgs, ApproveArgs, DenyArgs};
use crate::client::Client;
use crate::config::Settings;
use crate::output;

/// Most approvals one listing returns.
const APPROVAL_PAGE: u16 = 64;
/// Pages searched for the approval that a remembered rule belongs to.
const MAX_APPROVAL_PAGES: usize = 8;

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
        before: args.before,
        limit: args.limit,
    };
    let listed = list_on(&mut client, master, read, args.full).await;
    let own = client.own_device(master);
    client.shutdown().await;
    let (approvals, next) = listed?;
    if json {
        let rows: Vec<_> = approvals
            .iter()
            .map(|(approval, full)| output::approval(approval, full))
            .collect();
        output::json_line(&json!({ "approvals": rows, "next": next }))?;
    } else if approvals.is_empty() {
        output::line("no approvals")?;
    } else {
        for (approval, full) in &approvals {
            output::line(&approval_text(approval, full, own))?;
            if let Some(diff) = &full.diff {
                output::line(&diff_text(diff))?;
            }
        }
        if let Some(next) = next {
            output::note(&format!("more approvals; continue with --before {next}"))?;
        }
    }
    Ok(Exit::Success)
}

/// What `--full` read of one approval.
#[derive(Debug, Default)]
pub(crate) struct Full {
    /// The complete arguments, when the listing holds only a preview.
    pub(crate) args: Option<String>,
    /// The diff of the change it proposes.
    pub(crate) diff: Option<String>,
}

/// Approvals, each with what was read of it, and where the next page starts.
type Listed = (Vec<(ApprovalSummaryView, Full)>, Option<u64>);

async fn list_on(
    client: &mut Client,
    master: MasterId,
    read: ReadRequest,
    full: bool,
) -> Result<Listed, Error> {
    let IntentReply::Approvals { approvals, next } = client.request(Intent::Read(read)).await?
    else {
        return Err(unexpected());
    };
    let mut rows = Vec::with_capacity(approvals.len());
    for approval in approvals {
        let mut read = Full::default();
        if full && approval.args.is_some() {
            read.args = Some(exact_args(client, master, &approval).await?);
        }
        if let Some(diff) = approval.proposed_diff.as_ref().filter(|_| full) {
            read.diff = Some(stored_diff(client, approval.session, diff).await?);
        }
        rows.push((approval, read));
    }
    Ok((rows, next))
}

/// Reads the committed argument bytes of one approval, checked against their digest.
async fn exact_args(
    client: &mut Client,
    master: MasterId,
    approval: &ApprovalSummaryView,
) -> Result<String, Error> {
    let invalid = |error| cli_err!(Runtime, "the approval's arguments could not be read", error);
    let chunk = super::blob_chunk(client, master)?;
    let mut reader = ToolArgsText::new(
        approval.session,
        ToolArgsOf::Approval(approval.approval),
        approval.args_digest,
        approval.args_size,
        chunk,
    )
    .map_err(invalid)?;
    let mut step = reader.start().map_err(invalid)?;
    loop {
        let read = match step {
            BlobTextStep::Done(text) => return Ok(text),
            BlobTextStep::Read(read) => read,
        };
        let IntentReply::ToolArgs(range) = client.request(Intent::Read(read)).await? else {
            return Err(unexpected());
        };
        step = reader.push(range).map_err(invalid)?;
    }
}

/// Reads the stored diff of one approval, checked against its digest.
async fn stored_diff(
    client: &mut Client,
    session: Q<SessionId>,
    diff: &DiffSummaryView,
) -> Result<String, Error> {
    let invalid = |error| cli_err!(Runtime, "the approval's change could not be read", error);
    let chunk = super::blob_chunk(client, session.master())?;
    let mut reader = BlobText::new(session, diff.blob.clone(), chunk).map_err(invalid)?;
    let mut step = reader.start().map_err(invalid)?;
    loop {
        let read = match step {
            BlobTextStep::Done(text) => return Ok(text),
            BlobTextStep::Read(read) => read,
        };
        let IntentReply::BlobChunk(range) = client.request(Intent::Read(read)).await? else {
            return Err(unexpected());
        };
        step = reader.push(range).map_err(invalid)?;
    }
}

/// The diff set in under its approval, without anything a terminal would act on.
fn diff_text(diff: &str) -> String {
    let lines: Vec<String> = tui_inline::sanitize(diff)
        .lines()
        .map(|line| format!("    {line}").trim_end().to_owned())
        .collect();
    lines.join("\n")
}

fn approval_text(approval: &ApprovalSummaryView, full: &Full, own: Option<DeviceId>) -> String {
    let args = full.args.as_deref().unwrap_or(&approval.args_preview);
    let mut text = format!(
        "{}  {}  {}  {}: {}{}",
        approval.session.id(),
        approval.approval,
        client_present::approval_state(approval.state).headline(client_present::Case::Lower),
        approval.tool,
        args.replace(['\n', '\r'], " "),
        crate::plain::folder_note(&approval.tool, args),
    );
    let hint = if full.diff.is_none() {
        "; --full prints the change"
    } else {
        ""
    };
    let diff = approval.proposed_diff.as_ref();
    if let Some(note) = crate::plain::change_note(&approval.tool, diff, hint) {
        text.push_str(&format!("  ({note})"));
    }
    if full.args.is_none() && approval.args.is_some() {
        text.push_str(&format!(
            "  ({}; --full prints them all)",
            client_present::incomplete_args().to_lowercase()
        ));
    }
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

/// The environment the approval's call would run in, which a remembered command rule must
/// name; `None` for the baseline or an approval this master no longer lists.
async fn environment_of(
    client: &mut Client,
    session: Q<SessionId>,
    approval: ApprovalId,
) -> Result<Option<EnvironmentIdentity>, Error> {
    let mut before = None;
    for _ in 0..MAX_APPROVAL_PAGES {
        let read = ReadRequest::ListApprovals {
            master: session.master(),
            session: Some(*session.id()),
            // An answer sent again with its key names an approval that is resolved by now.
            filter: ApprovalFilter::Recent,
            before,
            limit: APPROVAL_PAGE,
        };
        let IntentReply::Approvals { approvals, next } = client.request(Intent::Read(read)).await?
        else {
            return Err(unexpected());
        };
        if let Some(found) = approvals.iter().find(|found| found.approval == approval) {
            return Ok(found.environment);
        }
        if next.is_none() {
            break;
        }
        before = next;
    }
    Ok(None)
}

async fn respond_on(
    client: &mut Client,
    master: MasterId,
    (session, approval): (SessionId, ApprovalId),
    decision: ApprovalDecision,
    remember: Option<AllowRule>,
    json: bool,
) -> Result<Exit, Error> {
    let remember = match remember {
        Some(rule) if rule.effect == ToolEffect::RunProcess => {
            let environment = environment_of(client, Q::new(master, session), approval).await?;
            Some(AllowRule {
                environment,
                ..rule
            })
        }
        other => other,
    };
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
