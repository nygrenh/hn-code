//! Context, output and reasoning parameters as typed in the form.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::fmt;

use client_state::view::{
    ContextWindow, ProfileParams, ProviderKind, ReasoningChoice, ReasoningLevel,
    ReasoningVisibility, WindowSource,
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

/// Effort levels accepted by the provider kinds.
pub(crate) fn efforts() -> Vec<ReasoningLevel> {
    let mut levels = vec![
        ReasoningLevel::Minimal,
        ReasoningLevel::Low,
        ReasoningLevel::Medium,
        ReasoningLevel::High,
    ];
    levels.extend([ReasoningLevel::XHigh, ReasoningLevel::Max]);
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
    /// Where the context window size came from; typing makes it `User`.
    pub(crate) window_source: WindowSource,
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
            ReasoningChoice::Default | ReasoningChoice::Unknown(_) => {
                (ReasoningMode::Default, ReasoningLevel::Medium, None)
            }
        };
        Self {
            context_window: number(params.context_window.map(|window| window.tokens)),
            window_source: params
                .context_window
                .map_or(WindowSource::User, |window| window.source),
            max_output: number(params.max_output_tokens),
            temperature_milli: params.temperature_milli,
            mode,
            effort,
            budget: number(budget),
            hidden: params.reasoning_visibility == ReasoningVisibility::Hidden,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ParamsIssue {
    ContextWindow,
    MaxOutput,
    UnsupportedEffort,
    Budget,
    UnsupportedBudget,
    UnsupportedVisibility,
}

impl ParamsIssue {
    pub(crate) const fn text(self) -> &'static str {
        match self {
            Self::ContextWindow => "The context window must be a whole number of tokens",
            Self::MaxOutput => "The longest answer must be a whole number of tokens",
            Self::UnsupportedEffort => "This provider does not offer that effort",
            Self::Budget => "The thinking budget must be a whole number of tokens",
            Self::UnsupportedBudget => "Only OpenRouter takes a thinking budget",
            Self::UnsupportedVisibility => "Only OpenRouter can hide reasoning text",
        }
    }
}

/// A blank field or a positive count.
fn count(text: &str, issue: ParamsIssue) -> Result<Option<u32>, ParamsIssue> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse::<u32>() {
        Ok(n) if n > 0 => Ok(Some(n)),
        _ => Err(issue),
    }
}

impl ParamsDraft {
    /// Applies an edit.
    pub(crate) fn apply(&mut self, message: ParamsMsg) {
        match message {
            ParamsMsg::ContextWindow(text) => {
                self.context_window = text;
                self.window_source = WindowSource::User;
            }
            ParamsMsg::MaxOutput(text) => self.max_output = text,
            ParamsMsg::Mode(mode) => self.mode = mode,
            ParamsMsg::Effort(level) => self.effort = level,
            ParamsMsg::Budget(text) => self.budget = text,
            ParamsMsg::Hidden(on) => self.hidden = on,
        }
    }

    /// The context window and max output, or why they cannot be sent.
    pub(crate) fn limits(&self) -> Result<(Option<ContextWindow>, Option<u32>), ParamsIssue> {
        let tokens = count(&self.context_window, ParamsIssue::ContextWindow)?;
        Ok((
            tokens.map(|tokens| ContextWindow {
                tokens,
                source: self.window_source,
            }),
            count(&self.max_output, ParamsIssue::MaxOutput)?,
        ))
    }

    /// The reasoning choice for `kind`, or why it cannot be sent.
    pub(super) fn reasoning_choice(
        &self,
        kind: ProviderKind,
    ) -> Result<ReasoningChoice, ParamsIssue> {
        let openrouter = kind == ProviderKind::OpenRouter;
        Ok(match self.mode {
            ReasoningMode::Default => ReasoningChoice::Default,
            ReasoningMode::Off => ReasoningChoice::Off,
            ReasoningMode::Effort if efforts().contains(&self.effort) => {
                ReasoningChoice::Effort(self.effort)
            }
            ReasoningMode::Effort => return Err(ParamsIssue::UnsupportedEffort),
            ReasoningMode::Budget if openrouter => {
                let why = ParamsIssue::Budget;
                ReasoningChoice::Budget(count(&self.budget, why)?.ok_or(why)?)
            }
            ReasoningMode::Budget => return Err(ParamsIssue::UnsupportedBudget),
        })
    }

    pub(super) fn visibility(
        &self,
        kind: ProviderKind,
    ) -> Result<ReasoningVisibility, ParamsIssue> {
        match (self.hidden, kind) {
            (false, _) => Ok(ReasoningVisibility::Shown),
            (true, ProviderKind::OpenRouter) => Ok(ReasoningVisibility::Hidden),
            (true, _) => Err(ParamsIssue::UnsupportedVisibility),
        }
    }

    /// The parameters to send for `kind`, or why they cannot be sent.
    pub(crate) fn to_params(&self, kind: ProviderKind) -> Result<ProfileParams, ParamsIssue> {
        let (context_window, max_output_tokens) = self.limits()?;
        Ok(ProfileParams {
            context_window,
            max_output_tokens,
            temperature_milli: self.temperature_milli,
            reasoning: self.reasoning_choice(kind)?,
            reasoning_visibility: self.visibility(kind)?,
        })
    }

    /// The context window, if the field holds a valid size.
    pub(super) fn window(&self) -> Option<ContextWindow> {
        let tokens = count(&self.context_window, ParamsIssue::ContextWindow).ok()??;
        Some(ContextWindow {
            tokens,
            source: self.window_source,
        })
    }

    /// Replaces the context window; `None` empties the field.
    pub(super) fn set_window(&mut self, window: Option<ContextWindow>) {
        self.context_window = window.map_or_else(String::new, |window| window.tokens.to_string());
        self.window_source = window.map_or(WindowSource::User, |window| window.source);
    }

    /// Drops choices `kind` does not take.
    pub(crate) fn fit(&mut self, kind: ProviderKind) {
        if kind != ProviderKind::OpenRouter {
            self.hidden = false;
            if self.mode == ReasoningMode::Budget {
                self.mode = ReasoningMode::Default;
            }
        }
        if !efforts().contains(&self.effort) {
            self.effort = ReasoningLevel::High;
        }
    }
}
