//! Allow-rule text (`--remember` and the inline prompt) and approval wording.
//!
//! A rule is `TOOL:EFFECT[:MATCHER]`. `TOOL` is a tool name or `*`, `EFFECT`
//! an effect name such as `run_process`, and `MATCHER` is `*` (any arguments,
//! the default), `argv=WORD…` (a command whose argv starts with these
//! space-separated words) or `glob=PATTERN` (paths matching a glob).
use crate::prelude::*;

use client_state::re_exports::DeviceId;
use client_state::view::{
    Actor, AllowRule, ApprovalState, ContentView, RuleMatcher, ToolCallView, ToolEffect,
};

/// Every effect a rule can name.
const EFFECTS: [ToolEffect; 5] = [
    ToolEffect::ReadWorkspace,
    ToolEffect::WriteWorkspace,
    ToolEffect::RunProcess,
    ToolEffect::Network,
    ToolEffect::External,
];
/// Effects in the order a suggested rule prefers them: the most consequential.
const PREFERENCE: [ToolEffect; 5] = [
    ToolEffect::RunProcess,
    ToolEffect::WriteWorkspace,
    ToolEffect::Network,
    ToolEffect::External,
    ToolEffect::ReadWorkspace,
];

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
        .find(|known| known.name() == Some(effect))
        .ok_or_else(|| malformed("unknown effect"))?;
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
    })
}

/// The text [`parse_rule`] reads back as `rule`.
pub(crate) fn format_rule(rule: &AllowRule) -> String {
    let matcher = match &rule.matcher {
        RuleMatcher::Any => String::from("*"),
        RuleMatcher::ArgvPrefix(argv) => format!("argv={}", argv.join(" ")),
        RuleMatcher::PathGlob(glob) => format!("glob={glob}"),
    };
    format!("{}:{}:{matcher}", rule.tool, rule.effect)
}

/// The rule approve-and-remember offers for `call`: its tool, its most
/// consequential effect, and the program (`run_command{command}`) or file
/// (`read_file`/`edit`/`write{path}`) when the arguments name one plainly.
pub(crate) fn suggest_rule(call: &ToolCallView) -> Option<AllowRule> {
    let effect = PREFERENCE
        .into_iter()
        .find(|effect| call.effects.contains(effect))?;
    let args = match &call.args {
        ContentView::Inline(text) => serde_json::from_str::<serde_json::Value>(text).ok(),
        ContentView::Blob { .. } => None,
    };
    let field = |name: &str| {
        args.as_ref()
            .and_then(|args| args.get(name))
            .and_then(serde_json::Value::as_str)
    };
    let program = field("command")
        .and_then(simple_argv)
        .and_then(|argv| argv.into_iter().next());
    let path = field("path").filter(|path| plain_path(path));
    let matcher = match (effect, program, path) {
        (ToolEffect::RunProcess, Some(program), _) => RuleMatcher::ArgvPrefix(vec![program]),
        (ToolEffect::WriteWorkspace | ToolEffect::ReadWorkspace, _, Some(path)) => {
            RuleMatcher::PathGlob(path.to_owned())
        }
        _ => RuleMatcher::Any,
    };
    Some(AllowRule {
        tool: call.tool.clone(),
        effect,
        matcher,
    })
}

/// Splits `command` into argv only when no shell syntax could change what runs.
///
/// Mirrors `run_command`'s policy subject in tau-tools-workspace (an adapter
/// the CLI may not depend on); `tests::approval` pins the shared cases.
pub(crate) fn simple_argv(command: &str) -> Option<Vec<String>> {
    let plain = command.chars().all(|character| {
        character.is_ascii_alphanumeric()
            || character == ' '
            || character == '\t'
            || matches!(
                character,
                '_' | '-' | '.' | '/' | '=' | ':' | ',' | '+' | '@' | '%'
            )
    });
    let words: Vec<String> = command.split_whitespace().map(str::to_owned).collect();
    // A leading `NAME=value` is an assignment, not the program.
    let assigns = words.first().is_some_and(|word| word.contains('='));
    (plain && !words.is_empty() && !assigns).then_some(words)
}

/// A relative `/`-separated path with no `.`/`..` parts or glob syntax, so it
/// matches as a glob exactly the normalized path the tool reports.
fn plain_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['*', '?', '[', ']', '{', '}', '\\'])
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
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

/// The message of a late answer: how the approval was resolved and by whom.
pub(crate) fn resolved_message(
    state: ApprovalState,
    by: Option<Actor>,
    own: Option<DeviceId>,
) -> String {
    format!(
        "the approval was already resolved: {state} by {}",
        actor_text(by, own)
    )
}
