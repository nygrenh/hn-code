//! The allow-rule approve-and-remember offers, and its editable draft.
use crate::prelude::*;

use client_state::view::{AllowRule, ContentView, RuleMatcher, ToolCallView, ToolEffect};

/// Effects in the order a suggested rule prefers them: the most consequential.
const PREFERENCE: [ToolEffect; 5] = [
    ToolEffect::RunProcess,
    ToolEffect::WriteWorkspace,
    ToolEffect::Network,
    ToolEffect::External,
    ToolEffect::ReadWorkspace,
];

/// The rule approve-and-remember offers for `call`: its tool, its most
/// consequential effect, and the program (`command`) or file (`path`) when the
/// arguments name one plainly; `None` when the call declares no known effect.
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
/// Same policy as the CLI's suggested rule and `run_command`'s policy subject.
pub(crate) fn simple_argv(command: &str) -> Option<Vec<String>> {
    let plain = command.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(
                c,
                ' ' | '\t' | '_' | '-' | '.' | '/' | '=' | ':' | ',' | '+' | '@' | '%'
            )
    });
    let words: Vec<String> = command.split_whitespace().map(str::to_owned).collect();
    // A leading `NAME=value` is an assignment, not the program.
    let assigns = words.first().is_some_and(|word| word.contains('='));
    (plain && !words.is_empty() && !assigns).then_some(words)
}

/// A relative `/`-separated path with no `.`/`..` parts or glob syntax.
fn plain_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['*', '?', '[', ']', '{', '}', '\\'])
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Which matcher a draft rule uses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MatcherKind {
    /// Any arguments.
    Any,
    /// A command whose argv starts with words.
    ArgvPrefix,
    /// Paths matching a glob.
    PathGlob,
}

impl MatcherKind {
    pub(crate) const ALL: [Self; 3] = [Self::Any, Self::ArgvPrefix, Self::PathGlob];

    /// Short label for the selector.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Any => "Any arguments",
            Self::ArgvPrefix => "Command prefix",
            Self::PathGlob => "Path glob",
        }
    }
}

/// An editable remember rule; each matcher keeps its own text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RuleDraft {
    tool: String,
    effect: ToolEffect,
    /// Selected matcher.
    pub(crate) kind: MatcherKind,
    /// Space-separated argv prefix.
    pub(crate) argv: String,
    /// Path glob.
    pub(crate) glob: String,
}

impl RuleDraft {
    /// A draft starting from `rule`.
    pub(crate) fn from_rule(rule: &AllowRule) -> Self {
        let (kind, argv, glob) = match &rule.matcher {
            RuleMatcher::ArgvPrefix(argv) => {
                (MatcherKind::ArgvPrefix, argv.join(" "), String::new())
            }
            RuleMatcher::PathGlob(glob) => (MatcherKind::PathGlob, String::new(), glob.clone()),
            RuleMatcher::Any => (MatcherKind::Any, String::new(), String::new()),
        };
        Self {
            tool: rule.tool.clone(),
            effect: rule.effect,
            kind,
            argv,
            glob,
        }
    }

    /// The tool the rule allows.
    pub(crate) fn tool(&self) -> &str {
        &self.tool
    }

    /// The effect the rule allows.
    pub(crate) const fn effect(&self) -> ToolEffect {
        self.effect
    }

    /// The text the selected matcher edits; `None` for [`MatcherKind::Any`].
    pub(crate) fn text(&self) -> Option<&str> {
        match self.kind {
            MatcherKind::Any => None,
            MatcherKind::ArgvPrefix => Some(&self.argv),
            MatcherKind::PathGlob => Some(&self.glob),
        }
    }

    /// Replaces the selected matcher's text.
    pub(crate) fn set_text(&mut self, text: String) {
        match self.kind {
            MatcherKind::Any => {}
            MatcherKind::ArgvPrefix => self.argv = text,
            MatcherKind::PathGlob => self.glob = text,
        }
    }

    /// The rule to send; `None` while the selected matcher's text is blank.
    pub(crate) fn rule(&self) -> Option<AllowRule> {
        let matcher = match self.kind {
            MatcherKind::Any => RuleMatcher::Any,
            MatcherKind::ArgvPrefix => {
                let argv: Vec<String> = self.argv.split_whitespace().map(str::to_owned).collect();
                if argv.is_empty() {
                    return None;
                }
                RuleMatcher::ArgvPrefix(argv)
            }
            MatcherKind::PathGlob => {
                let glob = self.glob.trim();
                if glob.is_empty() {
                    return None;
                }
                RuleMatcher::PathGlob(glob.to_owned())
            }
        };
        Some(AllowRule {
            tool: self.tool.clone(),
            effect: self.effect,
            matcher,
        })
    }
}
