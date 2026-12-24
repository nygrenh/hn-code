//! Allow-rule text (`--remember` and the inline prompt) and approval wording.
//!
//! A rule is `TOOL:EFFECT[:MATCHER]`. `TOOL` is a tool name or `*`, `EFFECT`
//! `write_workspace` or `run_process`, and `MATCHER` is `*` (any arguments,
//! the default), `argv=WORD…` (a command whose argv starts with these
//! space-separated words) or `glob=PATTERN` (paths matching a glob).
use crate::prelude::*;

use client_state::re_exports::DeviceId;
use client_state::view::{
    Actor, AllowRule, ApprovalState, DeviceInfoView, PlanRefusal, RuleMatcher, ToolEffect,
};

/// Every effect a rule can name. Reads never ask, and no tool uses the others.
const EFFECTS: [ToolEffect; 2] = [ToolEffect::WriteWorkspace, ToolEffect::RunProcess];

/// Parses a rule.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for a missing or unknown part; nothing is sent.
pub(crate) fn parse_rule(text: &str) -> Result<AllowRule, Error> {
    parse_rule_of(text, "--remember")
}

/// Parses a rule given with `flag`, which the error message names.
///
/// # Errors
///
/// As [`parse_rule`].
pub(crate) fn parse_rule_of(text: &str, flag: &str) -> Result<AllowRule, Error> {
    let malformed = |why: &str| {
        cli_err!(
            Usage,
            format!("malformed {flag} rule: {why}; expected TOOL:EFFECT[:MATCHER]")
        )
    };
    let mut parts = text.splitn(3, ':');
    let tool = parts.next().unwrap_or_default().trim();
    let effect = parts.next().ok_or_else(|| malformed("no effect"))?.trim();
    let matcher = parts.next().map(str::trim);
    if tool.is_empty() || tool.chars().any(char::is_whitespace) {
        return Err(malformed("bad tool name"));
    }
    let effect = EFFECTS
        .into_iter()
        .find(|known| known.wire_name() == effect)
        .ok_or_else(|| match effect {
            "read_workspace" => malformed("reads are always allowed, so the rule would do nothing"),
            "network" | "external" => {
                malformed("no tool uses this effect, so the rule would do nothing")
            }
            _ => malformed("unknown effect"),
        })?;
    let matcher = match matcher {
        None | Some("*") => RuleMatcher::Any,
        Some(rest) => {
            if let Some(words) = rest.strip_prefix("argv=") {
                let argv: Vec<String> = words.split_whitespace().map(str::to_owned).collect();
                if argv.is_empty() {
                    return Err(malformed("empty argv prefix"));
                }
                RuleMatcher::ArgvPrefix(argv)
            } else if let Some(glob) = rest.strip_prefix("glob=") {
                if glob.is_empty() {
                    return Err(malformed("empty glob"));
                }
                RuleMatcher::PathGlob(glob.to_owned())
            } else {
                return Err(malformed("unknown matcher"));
            }
        }
    };
    Ok(AllowRule {
        tool: tool.to_owned(),
        effect,
        matcher,
        environment: None,
    })
}

/// The text [`parse_rule`] reads back as `rule`.
pub(crate) fn format_rule(rule: &AllowRule) -> String {
    let matcher = match &rule.matcher {
        RuleMatcher::Any => String::from("*"),
        RuleMatcher::ArgvPrefix(argv) => format!("argv={}", argv.join(" ")),
        RuleMatcher::PathGlob(glob) => format!("glob={glob}"),
    };
    format!("{}:{}:{matcher}", rule.tool, rule.effect.wire_name())
}

/// The text of `rule` for a prompt, with the environment it is bound to.
pub(crate) fn remember_text(rule: &AllowRule) -> String {
    let text = format_rule(rule);
    match client_present::rule_scope(rule.effect, rule.environment) {
        Some(scope) => format!("{text} {scope}"),
        None => text,
    }
}

/// Who resolved an approval, from this device's point of view.
pub(crate) fn actor_text(by: Option<Actor>, own: Option<DeviceId>) -> String {
    match by {
        Some(Actor::Device(device)) if Some(device) == own => String::from("this device"),
        Some(Actor::Device(device)) => format!("device {device}"),
        Some(Actor::Master) => String::from("the master"),
        None => String::from("an unknown actor"),
    }
}

/// The device that acted, when it is not `own`: its name in `listed`, else "another device".
pub(crate) fn other_device(
    by: Option<Actor>,
    own: Option<DeviceId>,
    listed: &[DeviceInfoView],
) -> Option<String> {
    let Actor::Device(device) = by? else {
        return None;
    };
    if own == Some(device) {
        return None;
    }
    let row = listed.iter().find(|row| row.id == device);
    let name = row.map(|row| tui_inline::sanitize(&row.name));
    Some(
        name.filter(|name| !name.is_empty())
            .unwrap_or_else(|| String::from("another device")),
    )
}

/// Why the answer to a plan was not taken and what to do.
pub(crate) fn plan_refusal_text(
    refusal: PlanRefusal,
    own: Option<DeviceId>,
    listed: &[DeviceInfoView],
) -> String {
    let by = match refusal {
        PlanRefusal::Decided { by, .. } => by,
        PlanRefusal::Superseded
        | PlanRefusal::LeafMoved
        | PlanRefusal::TurnRunning
        | PlanRefusal::LaneNotEmpty => None,
    };
    let other = other_device(by, own, listed);
    let wording = client_present::plan_refusal(refusal, other.as_deref());
    match wording.detail {
        Some(detail) => format!("{}. {detail}", wording.headline),
        None => wording.headline.into_owned(),
    }
}

/// The message of a late answer: how the approval was resolved and by whom.
pub(crate) fn resolved_message(
    state: ApprovalState,
    by: Option<Actor>,
    own: Option<DeviceId>,
) -> String {
    format!(
        "the approval was already resolved: {} by {}",
        client_present::approval_state(state).headline(client_present::Case::Lower),
        actor_text(by, own)
    )
}
