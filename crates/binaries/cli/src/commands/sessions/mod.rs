//! `hn-code sessions show|rename|archive|unarchive|delete|search` and `hn-code policy show`.
use crate::prelude::*;

use client_state::re_exports::SessionId;
use client_state::view::{
    AllowRule, Intent, IntentReply, Mutation, Q, ReadRequest, SessionDetailView, SessionRuleView,
    UsageFreshness,
};
use serde_json::json;

use super::catalog::{archived, ask};
use super::unexpected;
use crate::approval::format_rule;
use crate::args::{SessionsDelete, SessionsRename, SessionsSearch};
use crate::config::Settings;
use crate::output;

/// Which lifecycle change to make.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Lifecycle {
    Archive,
    Unarchive,
}

/// Prints one session with its policy and allow-rules.
///
/// # Errors
///
/// Connection and request failures; an unknown session is [`ErrorKind::Rejected`].
pub(crate) async fn show(
    settings: &Settings,
    wanted: Option<&str>,
    session: SessionId,
    json: bool,
) -> Result<Exit, Error> {
    let reply = ask(settings, wanted, |master| {
        Intent::Read(ReadRequest::GetSession(Q::new(master, session)))
    })
    .await?;
    let IntentReply::SessionDetail(detail) = reply else {
        return Err(unexpected());
    };
    if json {
        output::json_line(&detail_json(&detail))?;
    } else {
        for line in detail_text(&detail) {
            output::line(&line)?;
        }
    }
    Ok(Exit::Success)
}

/// Prints how much of the model's space a session uses, as the master last measured it.
///
/// # Errors
///
/// Connection and request failures; an unknown session is [`ErrorKind::Rejected`].
pub(crate) async fn context(
    settings: &Settings,
    wanted: Option<&str>,
    session: SessionId,
    json: bool,
) -> Result<Exit, Error> {
    let reply = ask(settings, wanted, |master| {
        Intent::Read(ReadRequest::GetSession(Q::new(master, session)))
    })
    .await?;
    let IntentReply::SessionDetail(detail) = reply else {
        return Err(unexpected());
    };
    let usage = detail.context.as_ref();
    if json {
        output::json_line(&json!({ "context": usage.map(output::context) }))?;
    } else {
        let usage = usage.map(|usage| (usage, UsageFreshness::Current));
        for line in output::context_lines(usage, None) {
            output::line(&line)?;
        }
    }
    Ok(Exit::Success)
}

fn detail_json(detail: &SessionDetailView) -> serde_json::Value {
    let rules: Vec<_> = detail
        .allow_rules
        .iter()
        .map(|rule| {
            json!({
                "id": rule.id.to_string(),
                "tool": rule.tool,
                "effect": rule.effect.wire_name(),
                "rule": rule_text(rule),
                "environment": rule.environment.map(|identity| identity.to_string()),
            })
        })
        .collect();
    json!({
        "session": output::session(&detail.row),
        "mode": detail.mode.wire_name(),
        "default_profile": detail.default_profile.map(|profile| profile.to_string()),
        "active_leaf": detail.active_leaf.map(|turn| turn.to_string()),
        "allow_rules": rules,
    })
}

/// The rule as `--allow` text; `None` for a matcher this build does not know.
pub(super) fn rule_text(rule: &SessionRuleView) -> Option<String> {
    let matcher = rule.matcher.clone()?;
    Some(format_rule(&AllowRule {
        tool: rule.tool.clone(),
        effect: rule.effect,
        matcher,
        environment: rule.environment,
    }))
}

fn detail_text(detail: &SessionDetailView) -> Vec<String> {
    let mut lines = vec![
        output::session_text(&detail.row),
        format!("mode: {}", client_present::mode(detail.mode).headline),
        format!(
            "default profile: {}",
            detail
                .default_profile
                .map_or_else(|| String::from("(none)"), |profile| profile.to_string())
        ),
    ];
    if detail.allow_rules.is_empty() {
        lines.push(String::from("allow-rules: (none)"));
    }
    for rule in &detail.allow_rules {
        let text = rule_text(rule).unwrap_or_else(|| {
            format!(
                "{}:{}:(unknown matcher)",
                rule.tool,
                client_present::tool_effect(rule.effect).headline(client_present::Case::Lower)
            )
        });
        let bound = rule.environment.map_or_else(String::new, |identity| {
            format!(
                "  (environment {})",
                client_present::short_environment(identity)
            )
        });
        lines.push(format!("allow {}  {text}{bound}", rule.id));
    }
    lines
}

/// Renames a session.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for an empty title; connection and request failures.
pub(crate) async fn rename(
    settings: &Settings,
    wanted: Option<&str>,
    args: SessionsRename,
    json: bool,
) -> Result<Exit, Error> {
    if args.title.trim().is_empty() {
        return Err(cli_err!(Usage, "the title is empty"));
    }
    let reply = ask(settings, wanted, |master| {
        Intent::Mutate(Mutation::RenameSession {
            session: Q::new(master, args.session),
            title: args.title,
        })
    })
    .await?;
    print_row(reply, json, "renamed")
}

/// Archives or unarchives a session.
///
/// # Errors
///
/// Connection and request failures; a busy or queued session is
/// [`ErrorKind::Conflict`] (precondition failed) or [`ErrorKind::Rejected`].
pub(crate) async fn lifecycle(
    settings: &Settings,
    wanted: Option<&str>,
    session: SessionId,
    change: Lifecycle,
    json: bool,
) -> Result<Exit, Error> {
    let reply = ask(settings, wanted, |master| {
        let session = Q::new(master, session);
        Intent::Mutate(match change {
            Lifecycle::Archive => Mutation::ArchiveSession { session },
            Lifecycle::Unarchive => Mutation::UnarchiveSession { session },
        })
    })
    .await?;
    let verb = match change {
        Lifecycle::Archive => "archived",
        Lifecycle::Unarchive => "unarchived",
    };
    print_row(reply, json, verb)
}

fn print_row(reply: IntentReply, json: bool, verb: &str) -> Result<Exit, Error> {
    let IntentReply::Session(row, replayed) = reply else {
        return Err(unexpected());
    };
    if json {
        output::json_line(
            &json!({ "session": output::session(&row), "replayed": output::replayed(replayed) }),
        )?;
    } else {
        output::line(&format!("{verb} {}", output::session_text(&row)))?;
    }
    Ok(Exit::Success)
}

/// Deletes a session; needs `--yes`.
///
/// # Errors
///
/// [`ErrorKind::Usage`] without `--yes`, before connecting; connection and
/// request failures.
pub(crate) async fn delete(
    settings: &Settings,
    wanted: Option<&str>,
    args: SessionsDelete,
    json: bool,
) -> Result<Exit, Error> {
    if !args.yes {
        return Err(cli_err!(
            Usage,
            "deleting a session cannot be undone; confirm with --yes"
        ));
    }
    let reply = ask(settings, wanted, |master| {
        Intent::Mutate(Mutation::DeleteSession {
            session: Q::new(master, args.session),
        })
    })
    .await?;
    let IntentReply::SessionDeleted(session, replayed) = reply else {
        return Err(unexpected());
    };
    if json {
        output::json_line(&json!({
            "deleted": session.id().to_string(),
            "replayed": output::replayed(replayed),
        }))?;
    } else {
        output::line(&format!("deleted {}", session.id()))?;
    }
    Ok(Exit::Success)
}

/// Searches session titles.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for an empty or too long query; connection and
/// request failures.
pub(crate) async fn search(
    settings: &Settings,
    wanted: Option<&str>,
    args: SessionsSearch,
    json: bool,
) -> Result<Exit, Error> {
    let query = args.query.trim().to_owned();
    if query.is_empty() || query.len() > 200 {
        return Err(cli_err!(Usage, "the query must be 1 to 200 bytes"));
    }
    let reply = ask(settings, wanted, |master| {
        Intent::Read(ReadRequest::SearchSessions {
            master,
            query,
            project: args.project,
            include_archived: archived(args.archived),
            limit: args.limit,
        })
    })
    .await?;
    let IntentReply::Sessions { rows, .. } = reply else {
        return Err(unexpected());
    };
    if json {
        let sessions: Vec<_> = rows.iter().map(output::session).collect();
        output::json_line(&json!({ "sessions": sessions }))?;
    } else {
        for row in &rows {
            output::line(&output::session_text(row))?;
        }
    }
    Ok(Exit::Success)
}
