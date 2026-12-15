//! The editable draft of an approve-and-remember rule.
use crate::prelude::*;

use client_state::view::{AllowRule, RuleMatcher, ToolEffect};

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
    /// The matcher a scope stands for.
    pub(crate) const fn of(scope: client_present::RememberScope) -> Self {
        match scope {
            client_present::RememberScope::CommandStart => Self::ArgvPrefix,
            client_present::RememberScope::FilePattern => Self::PathGlob,
            client_present::RememberScope::Everything => Self::Any,
        }
    }

    /// The scope this matcher is shown as.
    pub(crate) const fn scope(self) -> client_present::RememberScope {
        match self {
            Self::ArgvPrefix => client_present::RememberScope::CommandStart,
            Self::PathGlob => client_present::RememberScope::FilePattern,
            Self::Any => client_present::RememberScope::Everything,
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
