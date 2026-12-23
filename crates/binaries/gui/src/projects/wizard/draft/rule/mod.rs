//! The allow-rule being typed in the permissions step.
use crate::prelude::*;

use client_state::view::{AllowRule, RuleMatcher, SessionRuleView, ToolEffect};

/// Which arguments a rule covers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RuleKind {
    Any,
    Command,
    Path,
}

impl RuleKind {
    pub(crate) const ALL: [Self; 3] = [Self::Any, Self::Command, Self::Path];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Any => "Anything",
            Self::Command => "Commands starting with",
            Self::Path => "Paths matching",
        }
    }
}

/// What a rule lets hn-code do, in words.
pub(crate) const fn effect_label(effect: ToolEffect) -> &'static str {
    match effect {
        ToolEffect::WriteWorkspace => "Edit project files",
        ToolEffect::RunProcess => "Run commands",
        _ => "Other actions",
    }
}

/// The effects a rule can name: reads never ask, and no tool uses the others.
pub(crate) const EFFECTS: [ToolEffect; 2] = [ToolEffect::WriteWorkspace, ToolEffect::RunProcess];

/// An allow-rule under construction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RuleDraft {
    /// A tool name, or `*` for any tool.
    pub(crate) tool: String,
    pub(crate) effect: ToolEffect,
    pub(crate) kind: RuleKind,
    /// Command words or a path glob, by `kind`.
    pub(crate) text: String,
}

impl Default for RuleDraft {
    fn default() -> Self {
        Self {
            tool: "*".into(),
            effect: ToolEffect::RunProcess,
            kind: RuleKind::Command,
            text: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RuleIssue {
    MissingTool,
    MissingCommand,
    MissingPath,
    Limit(usize),
}

impl RuleIssue {
    pub(crate) fn wording(self) -> client_present::Wording {
        use client_present::Wording;
        match self {
            Self::MissingTool => Wording::label("Name a tool, or use * for any tool"),
            Self::MissingCommand => Wording::label("Enter the start of the command")
                .with_detail("For example, cargo test."),
            Self::MissingPath => {
                Wording::label("Enter a path pattern").with_detail("For example, src/**.")
            }
            Self::Limit(maximum) => Wording::label("Too many permission rules")
                .with_detail(format!("A session can have at most {maximum} rules.")),
        }
    }
}

impl RuleDraft {
    /// The rule, or why it cannot be added yet.
    pub(crate) fn build(&self) -> Result<AllowRule, RuleIssue> {
        let tool = self.tool.trim();
        if tool.is_empty() {
            return Err(RuleIssue::MissingTool);
        }
        let matcher = match self.kind {
            RuleKind::Any => RuleMatcher::Any,
            RuleKind::Command => {
                let words: Vec<String> = self.text.split_whitespace().map(str::to_owned).collect();
                if words.is_empty() {
                    return Err(RuleIssue::MissingCommand);
                }
                RuleMatcher::ArgvPrefix(words)
            }
            RuleKind::Path => {
                let glob = self.text.trim();
                if glob.is_empty() {
                    return Err(RuleIssue::MissingPath);
                }
                RuleMatcher::PathGlob(glob.to_owned())
            }
        };
        Ok(AllowRule {
            tool: tool.to_owned(),
            effect: self.effect,
            matcher,
            environment: None,
        })
    }
}

/// A rule the session has, in one plain line.
pub(crate) fn describe_existing(rule: &SessionRuleView) -> String {
    rule.matcher.clone().map_or_else(
        || "A rule this version of hn-code cannot show".to_owned(),
        |matcher| {
            describe(&AllowRule {
                tool: rule.tool.clone(),
                effect: rule.effect,
                matcher,
                environment: rule.environment,
            })
        },
    )
}

/// A rule in one plain line.
pub(crate) fn describe(rule: &AllowRule) -> String {
    let what = effect_label(rule.effect);
    let tool = if rule.tool == "*" {
        String::new()
    } else {
        format!(" with {}", rule.tool)
    };
    match &rule.matcher {
        RuleMatcher::Any => format!("{what}{tool}, without asking"),
        RuleMatcher::ArgvPrefix(words) => {
            format!(
                "{what}{tool} when the command starts with {}",
                words.join(" ")
            )
        }
        RuleMatcher::PathGlob(glob) => format!("{what}{tool} on paths matching {glob}"),
    }
}
