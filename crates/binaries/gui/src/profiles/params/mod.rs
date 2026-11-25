//! Context, output and reasoning parameters as typed in the form.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::fmt;

use client_state::view::{
    ProfileParams, ProviderKind, ReasoningChoice, ReasoningLevel, ReasoningVisibility,
};

/// The reasoning mode picker.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ReasoningMode {
    /// The provider default.
    #[default]
    Default,
    /// No reasoning.
    Off,
    /// An effort level.
    Effort,
    /// A token budget; OpenRouter only.
    Budget,
}

impl fmt::Display for ReasoningMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Default => "Provider default",
            Self::Off => "Off",
            Self::Effort => "Effort",
            Self::Budget => "Token budget",
        })
    }
}

impl ReasoningMode {
    /// Modes `kind` accepts.
    pub(crate) fn choices(kind: Option<ProviderKind>) -> Vec<Self> {
        let mut modes = vec![Self::Default, Self::Off, Self::Effort];
        if kind == Some(ProviderKind::OpenRouter) {
            modes.push(Self::Budget);
        }
        modes
    }
}

/// Effort levels `kind` accepts; OpenAI-compatible endpoints stop at `high`.
pub(crate) fn efforts(kind: Option<ProviderKind>) -> Vec<ReasoningLevel> {
    let mut levels = vec![
        ReasoningLevel::Minimal,
        ReasoningLevel::Low,
        ReasoningLevel::Medium,
        ReasoningLevel::High,
    ];
    if kind == Some(ProviderKind::OpenRouter) {
        levels.extend([ReasoningLevel::XHigh, ReasoningLevel::Max]);
    }
    levels
}

/// Parameter edits.
#[derive(Clone, Debug)]
pub(crate) enum ParamsMsg {
    ContextWindow(String),
    MaxOutput(String),
    Mode(ReasoningMode),
    Effort(ReasoningLevel),
    Budget(String),
    /// Hides reasoning text; OpenRouter only.
    Hidden(bool),
}

/// Parameters as typed; blank numbers mean the provider default.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ParamsDraft {
    pub(crate) context_window: String,
    pub(crate) max_output: String,
    /// Kept from the edited profile; the form does not change it.
    pub(crate) temperature_milli: Option<u16>,
    pub(crate) mode: ReasoningMode,
    pub(crate) effort: ReasoningLevel,
    pub(crate) budget: String,
    pub(crate) hidden: bool,
}

impl Default for ParamsDraft {
    fn default() -> Self {
        Self::from(&ProfileParams::default())
    }
}

impl From<&ProfileParams> for ParamsDraft {
    fn from(params: &ProfileParams) -> Self {
        let number = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
        let (mode, effort, budget) = match params.reasoning {
            ReasoningChoice::Off => (ReasoningMode::Off, ReasoningLevel::Medium, None),
            ReasoningChoice::Effort(level) => (ReasoningMode::Effort, level, None),
            ReasoningChoice::Budget(tokens) => {
                (ReasoningMode::Budget, ReasoningLevel::Medium, Some(tokens))
            }
            _ => (ReasoningMode::Default, ReasoningLevel::Medium, None),
        };
        Self {
            context_window: number(params.context_window_tokens),
            max_output: number(params.max_output_tokens),
            temperature_milli: params.temperature_milli,
            mode,
            effort,
            budget: number(budget),
            hidden: params.reasoning_visibility == ReasoningVisibility::Hidden,
        }
    }
}

/// A blank field or a positive count.
fn count(text: &str, why: &'static str) -> Result<Option<u32>, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse::<u32>() {
        Ok(n) if n > 0 => Ok(Some(n)),
        _ => Err(why),
    }
}

impl ParamsDraft {
    /// The reasoning selection shown before the profile is submitted.
    pub(super) fn reasoning_label(&self) -> String {
        match self.mode {
            ReasoningMode::Default => "Provider default".into(),
            ReasoningMode::Off => "Off".into(),
            ReasoningMode::Effort => format!("Effort: {}", self.effort),
            ReasoningMode::Budget => format!("Token budget: {}", self.budget.trim()),
        }
    }

    /// Applies an edit.
    pub(crate) fn apply(&mut self, message: ParamsMsg) {
        match message {
            ParamsMsg::ContextWindow(text) => self.context_window = text,
            ParamsMsg::MaxOutput(text) => self.max_output = text,
            ParamsMsg::Mode(mode) => self.mode = mode,
            ParamsMsg::Effort(level) => self.effort = level,
            ParamsMsg::Budget(text) => self.budget = text,
            ParamsMsg::Hidden(on) => self.hidden = on,
        }
    }

    /// The parameters to send for `kind`, or why they cannot be sent.
    pub(crate) fn to_params(&self, kind: ProviderKind) -> Result<ProfileParams, &'static str> {
        let openrouter = kind == ProviderKind::OpenRouter;
        let reasoning = match self.mode {
            ReasoningMode::Default => ReasoningChoice::Default,
            ReasoningMode::Off => ReasoningChoice::Off,
            ReasoningMode::Effort if efforts(Some(kind)).contains(&self.effort) => {
                ReasoningChoice::Effort(self.effort)
            }
            ReasoningMode::Effort => return Err("This provider does not offer that effort"),
            ReasoningMode::Budget if openrouter => {
                let why = "The reasoning budget must be a positive token count";
                ReasoningChoice::Budget(count(&self.budget, why)?.ok_or(why)?)
            }
            ReasoningMode::Budget => return Err("Only OpenRouter takes a reasoning budget"),
        };
        if self.hidden && !openrouter {
            return Err("Only OpenRouter can hide reasoning text");
        }
        Ok(ProfileParams {
            context_window_tokens: count(
                &self.context_window,
                "The context window must be a positive token count",
            )?,
            max_output_tokens: count(
                &self.max_output,
                "Max output must be a positive token count",
            )?,
            temperature_milli: self.temperature_milli,
            reasoning,
            reasoning_visibility: if self.hidden {
                ReasoningVisibility::Hidden
            } else {
                ReasoningVisibility::Shown
            },
        })
    }

    /// Prefills limits from a catalogue model.
    pub(crate) fn prefill(&mut self, context: Option<u32>, max_output: Option<u32>) {
        if let Some(n) = context {
            self.context_window = n.to_string();
        }
        if let Some(n) = max_output {
            self.max_output = n.to_string();
        }
    }

    /// Drops choices `kind` does not take.
    pub(crate) fn fit(&mut self, kind: ProviderKind) {
        if kind != ProviderKind::OpenRouter {
            self.hidden = false;
            if self.mode == ReasoningMode::Budget {
                self.mode = ReasoningMode::Default;
            }
        }
        if !efforts(Some(kind)).contains(&self.effort) {
            self.effort = ReasoningLevel::High;
        }
    }
}
