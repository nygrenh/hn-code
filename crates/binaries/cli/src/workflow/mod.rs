use crate::prelude::*;

use crate::{
    ChatSession, CliCommand, Client, ClientTransport, Id, JsonCodec, Message, SecureChannel,
    command_identity, id_error, operation_deadline, print_queue_notification, receive_frame_until,
    send_frame,
};

pub(crate) fn workflow_cli_frame<S: client_core::re_exports::ReplicaStore>(
    client: &Client<S>,
    command: &CliCommand,
    request_id: RequestId,
) -> Result<protocol::Frame, Error> {
    Ok(match command {
        CliCommand::ApprovalList => client.list_tool_approvals_command(request_id),
        CliCommand::ApprovalRespond {
            approval_id,
            tool_call_id,
            decision,
        } => client.respond_tool_approval_command(
            request_id,
            Id::parse(approval_id)
                .map_err(|error| cli_err!(Startup, "approval id is invalid", error))?,
            tool_call_id,
            (*decision).into(),
        ),
        CliCommand::WorkspaceStatus => client.inspect_workspace_command(request_id),
        CliCommand::WorkspaceCommit { message, .. } => {
            client.commit_workspace_command(request_id, message)
        }
        CliCommand::WorkspaceApply { .. } => client.apply_workspace_command(request_id),
        CliCommand::WorkspaceOutput { path } => client.workspace_artifact_command(request_id, path),
        CliCommand::WorkspaceCleanup => client.cleanup_workspace_command(request_id),
        _ => {
            return Err(cli_err!(
                Startup,
                "command is not a coding workflow command"
            ));
        }
    })
}
pub(crate) fn print_approval_request(
    request: &protocol::ToolApprovalRequest,
    session_id: SessionId,
) {
    if request.session_id != session_id.into_uuid() {
        return;
    }
    println!(
        "\n[tool approval {}: {} call {}, expires in {} ms]\n{}\n/approve {} {} or /deny {} {}",
        request.approval_id,
        request.tool_name,
        request.tool_call_id,
        request.timeout_ms,
        request.arguments,
        request.approval_id,
        request.tool_call_id,
        request.approval_id,
        request.tool_call_id
    );
}
pub(crate) fn validate_workflow_response_session(
    frame: &protocol::Frame,
    session_id: SessionId,
) -> Result<(), Error> {
    frame
        .validate()
        .map_err(|error| cli_err!(Protocol, "coding workflow response is invalid", error))?;
    let response_session = match &frame.message {
        Message::ToolApprovalList(value) => value.session_id,
        Message::ToolApprovalResolved(value) => value.session_id,
        Message::WorkspaceInspection(value) => value.session_id,
        Message::WorkspaceResult(value) => value.session_id,
        Message::WorkspaceArtifact(value) => value.session_id,
        _ => {
            return Err(cli_err!(
                Protocol,
                "master returned an unexpected workflow response"
            ));
        }
    };
    if response_session != session_id.into_uuid() {
        return Err(cli_err!(
            Protocol,
            "master returned another session's workflow response"
        ));
    }
    Ok(())
}
pub(crate) fn print_workflow_response(
    frame: &protocol::Frame,
    session_id: SessionId,
) -> Result<(), Error> {
    validate_workflow_response_session(frame, session_id)?;
    match &frame.message {
        Message::ToolApprovalList(value) => {
            for request in &value.pending {
                print_approval_request(request, session_id);
            }
            if value.pending.is_empty() {
                println!("[no pending approvals]");
            }
        }
        Message::ToolApprovalResolved(value) => {
            println!("[approval {}: {:?}]", value.approval_id, value.decision)
        }
        Message::WorkspaceInspection(value) => println!(
            "[workspace {}]\nbase: {}\nhead: {}\nbranch: {}\n{}\n{}{}",
            value.path,
            value.base_revision,
            value.head_revision,
            value.branch,
            value.status,
            value.diff,
            if value.truncated {
                "\n[inspection truncated]"
            } else {
                ""
            }
        ),
        Message::WorkspaceResult(value) => {
            println!("[workspace command complete: {}]", value.revision)
        }
        Message::WorkspaceArtifact(value) => println!("{}", value.content),
        _ => {}
    }
    Ok(())
}
pub(crate) async fn receive_workflow_response<S: client_core::re_exports::ReplicaStore>(
    transport: &mut ClientTransport,
    channel: &mut SecureChannel,
    codec: &JsonCodec,
    client: &mut Client<S>,
    request_id: RequestId,
) -> Result<protocol::Frame, Error> {
    let deadline = operation_deadline();
    loop {
        let frame = receive_frame_until(transport, channel, codec, deadline).await?;
        let correlation = match &frame.message {
            Message::ToolApprovalRequest(request) => {
                print_approval_request(request, client.session_id());
                continue;
            }
            Message::QueueChanged(change) => {
                client
                    .apply_queue_change(change.clone())
                    .map_err(|error| cli_err!(Protocol, "queue change is invalid", error))?;
                print_queue_notification(change);
                continue;
            }
            Message::ToolApprovalList(value) => value.request_id,
            Message::ToolApprovalResolved(value) => value.request_id,
            Message::WorkspaceInspection(value) => value.request_id,
            Message::WorkspaceResult(value) => value.request_id,
            Message::WorkspaceArtifact(value) => value.request_id,
            Message::Error {
                request_id: Some(id),
                error,
            } if *id == request_id.into_uuid() => {
                return Err(cli_err!(Protocol, error.message.clone()));
            }
            _ => {
                return Err(cli_err!(
                    Protocol,
                    "master returned an unexpected workflow response"
                ));
            }
        };
        if correlation != request_id.into_uuid() {
            return Err(cli_err!(
                Protocol,
                "master returned another request's workflow response"
            ));
        }
        return Ok(frame);
    }
}
pub(crate) async fn chat_workflow<S: client_core::re_exports::ReplicaStore>(
    ctx: &mut ChatSession<'_, S>,
    name: &str,
    rest: &str,
) -> Result<(), Error> {
    let request_id = RequestId::new().map_err(id_error)?;
    let frame = match name {
        "approvals" => ctx.client.list_tool_approvals_command(request_id),
        "approve" | "deny" => {
            let mut tokens = rest.split_whitespace();
            let approval_id = tokens
                .next()
                .ok_or_else(|| cli_err!(Startup, "approval id is required"))?;
            let tool_call_id = tokens
                .next()
                .ok_or_else(|| cli_err!(Startup, "tool call id is required"))?;
            if tokens.next().is_some() {
                return Err(cli_err!(Startup, "approval response has extra arguments"));
            }
            ctx.client.respond_tool_approval_command(
                request_id,
                Id::parse(approval_id)
                    .map_err(|error| cli_err!(Startup, "approval id is invalid", error))?,
                tool_call_id,
                if name == "approve" {
                    protocol::ToolApprovalResponse::Approve
                } else {
                    protocol::ToolApprovalResponse::Deny
                },
            )
        }
        "workspace" => ctx.client.inspect_workspace_command(request_id),
        "commit" => ctx.client.commit_workspace_command(request_id, rest),
        "apply" => ctx.client.apply_workspace_command(request_id),
        "output" => ctx.client.workspace_artifact_command(request_id, rest),
        "cleanup" => ctx.client.cleanup_workspace_command(request_id),
        _ => return Err(cli_err!(Startup, "unknown coding workflow command")),
    };
    let mutating = matches!(name, "commit" | "apply");
    let identity = command_identity(frame.clone())?;
    let frame = if mutating {
        let durable_id = ctx.pending_store.acquire(identity, None).await?;
        match name {
            "commit" => ctx.client.commit_workspace_command(durable_id, rest),
            _ => ctx.client.apply_workspace_command(durable_id),
        }
    } else {
        frame
    };
    let correlated_id = match &frame.message {
        Message::Command(
            protocol::Command::CommitWorkspace { request_id, .. }
            | protocol::Command::ApplyWorkspace { request_id, .. },
        ) => RequestId::from_uuid(*request_id),
        _ => request_id,
    };
    send_frame(ctx.transport, ctx.channel, ctx.codec, &frame).await?;
    let response = receive_workflow_response(
        ctx.transport,
        ctx.channel,
        ctx.codec,
        ctx.client,
        correlated_id,
    )
    .await?;
    print_workflow_response(&response, ctx.session_id)?;
    if mutating {
        ctx.pending_store.clear(correlated_id, identity).await?;
    }
    Ok(())
}
