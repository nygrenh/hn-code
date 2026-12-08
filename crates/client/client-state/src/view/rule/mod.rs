//! The allow-rule approve-and-remember offers for a tool call.
use crate::prelude::*;

use super::codes::ToolEffect;
use super::intent::{AllowRule, RuleMatcher};
use super::session::ContentView;
use super::tool::ToolCallView;

/// Effects in the order a suggested rule prefers them: the most consequential.
const PREFERENCE: [ToolEffect; 5] = [
    ToolEffect::RunProcess,
    ToolEffect::WriteWorkspace,
    ToolEffect::Network,
    ToolEffect::External,
    ToolEffect::ReadWorkspace,
];

impl ToolCallView {
    /// The rule approve-and-remember offers: this tool, its most consequential
    /// effect, and the program (`command`) or file (`path`) when the inline JSON
    /// arguments name one plainly; else any arguments. `None` when the call
    /// declares no known effect.
    pub fn suggested_rule(&self) -> Option<AllowRule> {
        let effect = PREFERENCE
            .into_iter()
            .find(|effect| self.effects.contains(effect))?;
        let args = match &self.args {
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
        let matcher = match effect {
            ToolEffect::RunProcess => program.map_or(RuleMatcher::Any, |program| {
                RuleMatcher::ArgvPrefix(vec![program])
            }),
            ToolEffect::WriteWorkspace | ToolEffect::ReadWorkspace => path
                .map_or(RuleMatcher::Any, |path| {
                    RuleMatcher::PathGlob(path.to_owned())
                }),
            ToolEffect::Network | ToolEffect::External | ToolEffect::Unknown(_) => RuleMatcher::Any,
        };
        Some(AllowRule {
            tool: self.tool.clone(),
            effect,
            matcher,
        })
    }
}

/// Splits `command` into argv only when no shell syntax could change what runs:
/// ASCII words of `[A-Za-z0-9_\-./=:,+@%]`, the first not a `NAME=value`
/// assignment. `None` otherwise.
///
/// The same rule as `run_command`'s policy subject in hn-code-tools-workspace on POSIX masters.
pub fn simple_argv(command: &str) -> Option<Vec<String>> {
    let plain = command.chars().all(|character| {
        character.is_ascii_alphanumeric()
            || matches!(
                character,
                ' ' | '\t' | '_' | '-' | '.' | '/' | '=' | ':' | ',' | '+' | '@' | '%'
            )
    });
    let words: Vec<String> = command.split_whitespace().map(str::to_owned).collect();
    let assigns = words.first().is_some_and(|word| word.contains('='));
    (plain && !words.is_empty() && !assigns).then_some(words)
}

/// A relative `/`-separated path with no `.`/`..` parts or glob syntax, so as a
/// glob it matches exactly the normalized path the tool reports.
fn plain_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['*', '?', '[', ']', '{', '}', '\\'])
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}
