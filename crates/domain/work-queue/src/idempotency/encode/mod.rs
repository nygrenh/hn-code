//! The frozen digest encoding of each command. Enums hash as their storage text.
use crate::prelude::*;

use crate::{
    AllowMatcher, BackgroundPayload, CommandDigestBuilder, ControlPayload, ExecuteCommand,
    MessageContent, MoveTo, PolicyRuleChange, ProfileChoice, SetPolicy, StopScope, TimeoutChoice,
    TurnMessage, TurnOverrides, TurnPayload,
};

pub(super) fn command(builder: &mut CommandDigestBuilder, command: &WorkCommand) {
    match command {
        WorkCommand::Enqueue(enqueue) => {
            builder
                .text(enqueue.lane().kind().as_str())
                .text(enqueue.lane().key_str());
            payload(builder, enqueue.payload());
            overrides(builder, enqueue.overrides());
            delivery(builder, enqueue.delivery());
        }
        WorkCommand::Retry(retry) => {
            builder.bytes(retry.item.as_bytes());
            match retry.overrides {
                Some(value) => overrides(builder, value),
                None => {
                    builder.absent();
                }
            }
        }
        WorkCommand::Edit(edit) => edit_command(builder, edit),
        WorkCommand::Stop(scope) => stop_scope(builder, *scope),
        WorkCommand::SetTitle(title) => {
            builder.text(title.as_str());
        }
    }
}

fn edit_command(builder: &mut CommandDigestBuilder, edit: &EditCommand) {
    builder.bytes(edit.item().as_bytes());
    match edit {
        EditCommand::Move { expected, to, .. } => {
            builder.uint(u64::from(expected.get()));
            match to {
                MoveTo::Head => builder.text("head"),
                MoveTo::Tail => builder.text("tail"),
                MoveTo::Before(anchor) => builder.text("before").bytes(anchor.as_bytes()),
                MoveTo::After(anchor) => builder.text("after").bytes(anchor.as_bytes()),
            };
        }
        EditCommand::Replace {
            expected,
            payload: new_payload,
            ..
        } => {
            builder.uint(u64::from(expected.get()));
            payload(builder, new_payload);
        }
        EditCommand::SetOptions {
            expected,
            delivery: new_delivery,
            overrides: new_overrides,
            ..
        } => {
            builder.uint(u64::from(expected.get()));
            match new_delivery {
                Some(value) => delivery(builder, *value),
                None => {
                    builder.absent();
                }
            }
            match new_overrides {
                Some(value) => overrides(builder, *value),
                None => {
                    builder.absent();
                }
            }
        }
        EditCommand::Cancel { expected, .. } => match expected {
            Some(expected) => {
                builder.uint(u64::from(expected.get()));
            }
            None => {
                builder.absent();
            }
        },
    }
}

fn stop_scope(builder: &mut CommandDigestBuilder, scope: StopScope) {
    match scope {
        StopScope::RunningTurn => builder.text("running_turn"),
        StopScope::Item(item) => builder.text("item").bytes(item.as_bytes()),
        StopScope::Everything => builder.text("everything"),
    };
}

fn delivery(builder: &mut CommandDigestBuilder, value: Delivery) {
    builder.text(match value {
        Delivery::NextTurn => "next_turn",
        Delivery::Steer => "steer",
    });
}

fn overrides(builder: &mut CommandDigestBuilder, value: TurnOverrides) {
    match value.profile {
        Some(profile) => builder.bytes(profile.as_bytes()),
        None => builder.absent(),
    };
    match value.mode {
        Some(mode) => builder.text(mode.as_str()),
        None => builder.absent(),
    };
}

fn payload(builder: &mut CommandDigestBuilder, value: &ItemPayload) {
    builder.text(value.kind().as_str());
    match value {
        ItemPayload::Turn(TurnPayload::Turn(body)) => message(builder, body),
        ItemPayload::Turn(TurnPayload::Regenerate { turn }) => {
            builder.bytes(turn.as_bytes());
        }
        ItemPayload::Turn(TurnPayload::EditAndResend {
            turn,
            message: body,
        }) => {
            builder.bytes(turn.as_bytes());
            message(builder, body);
        }
        ItemPayload::Turn(TurnPayload::SetPolicy(body)) => policy(builder, body),
        ItemPayload::Turn(TurnPayload::SetActiveBranch { leaf }) => {
            builder.bytes(leaf.as_bytes());
        }
        ItemPayload::Turn(TurnPayload::CarryOutPlan(work)) => {
            builder
                .bytes(work.plan.as_bytes())
                .bytes(work.leaf.as_bytes())
                .text(work.start.as_str());
            match &work.note {
                Some(note) => builder.text(note.as_str()),
                None => builder.absent(),
            };
        }
        ItemPayload::Turn(TurnPayload::Summarise { focus }) => {
            match focus {
                Some(focus) => builder.text(focus.as_str()),
                None => builder.absent(),
            };
        }
        ItemPayload::Turn(TurnPayload::SelectContextRoot(select)) => {
            builder.bytes(select.turn.as_bytes());
            match select.root {
                Some(root) => builder.bytes(root.as_bytes()),
                None => builder.absent(),
            };
        }
        ItemPayload::Workspace(command) => execute(builder, command),
        ItemPayload::Background(BackgroundPayload::GenerateTitle { from_turn }) => {
            builder.bytes(from_turn.as_bytes());
        }
        ItemPayload::Control(ControlPayload::Stop(scope)) => stop_scope(builder, *scope),
        ItemPayload::Control(ControlPayload::SetTitle(title)) => {
            builder.text(title.as_str());
        }
    }
}

fn message(builder: &mut CommandDigestBuilder, value: &TurnMessage) {
    match value.content() {
        MessageContent::Inline(text) => {
            builder.text("inline").text(text.as_str());
        }
        MessageContent::Blob {
            digest,
            preview,
            len,
            media_type,
        } => {
            builder
                .text("blob")
                .bytes(digest.as_bytes())
                .text(preview.as_str())
                .uint(*len)
                .text(media_type.as_str());
        }
    }
    builder.uint(count(value.attachments().len()));
    for attachment in value.attachments() {
        builder
            .bytes(attachment.digest.as_bytes())
            .text(attachment.name.as_str())
            .uint(attachment.size)
            .text(attachment.media_type.as_str());
    }
}

fn policy(builder: &mut CommandDigestBuilder, value: &SetPolicy) {
    match value.mode() {
        Some(mode) => builder.text(mode.as_str()),
        None => builder.absent(),
    };
    match value.default_profile() {
        ProfileChoice::Keep => builder.text("keep"),
        ProfileChoice::Clear => builder.text("clear"),
        ProfileChoice::Set(profile) => builder.text("set").bytes(profile.as_bytes()),
    };
    match value.approval_timeout() {
        TimeoutChoice::Keep => builder.text("keep"),
        TimeoutChoice::Clear => builder.text("clear"),
        TimeoutChoice::Set(timeout) => builder.text("set").uint(timeout.as_millis()),
    };
    builder.uint(count(value.rules().len()));
    for change in value.rules() {
        match change {
            PolicyRuleChange::Remove(rule) => {
                builder.text("remove").bytes(rule.as_bytes());
            }
            PolicyRuleChange::Add(rule) => {
                builder
                    .text("add")
                    .text(rule.tool.as_str())
                    .text(rule.effect.as_str());
                match &rule.matcher {
                    AllowMatcher::Any => builder.text("any"),
                    AllowMatcher::ArgvPrefix(pattern) => {
                        builder.text("argv_prefix").text(pattern.as_str())
                    }
                    AllowMatcher::PathGlob(pattern) => {
                        builder.text("path_glob").text(pattern.as_str())
                    }
                };
                match &rule.environment {
                    Some(environment) => builder.bytes(environment.as_bytes()),
                    None => builder.absent(),
                };
            }
        }
    }
}

fn execute(builder: &mut CommandDigestBuilder, command: &ExecuteCommand) {
    builder.uint(count(command.argv.as_slice().len()));
    for arg in command.argv.as_slice() {
        builder.text(arg);
    }
    builder
        .text(command.cwd.as_str())
        .uint(u64::from(command.timeout.as_millis()));
}

fn count(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(u64::MAX)
}
