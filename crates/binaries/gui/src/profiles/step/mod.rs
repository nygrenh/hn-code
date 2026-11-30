//! The wizard's steps and which of them apply to the draft.
use crate::prelude::*;

use client_state::view::{ModelParam, ModelView};

use crate::wizard::{Flow, Submission};

use super::{MAX_PROFILE_NAME, ParamsDraft, ProfileForm, ReasoningMode};

/// One screen of the profile wizard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Step {
    Provider,
    Connection,
    Model,
    Reasoning,
    Routing,
    Name,
    Review,
}

impl Step {
    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::Provider => "Provider",
            Self::Connection => "Connection",
            Self::Model => "Model",
            Self::Reasoning => "Reasoning",
            Self::Routing => "Routing and fallbacks",
            Self::Name => "Name",
            Self::Review => "Review",
        }
    }
}

/// A field a validation message is about.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Field {
    Master,
    Provider,
    Key,
    BaseUrl,
    Model,
    Limits,
    Reasoning,
    Routing,
    Name,
    /// Nothing differs from the stored profile.
    Unchanged,
}

impl ProfileForm {
    /// Whether the picked model can reason; true while that is unknown.
    pub(crate) fn reasoning_applies(&self) -> bool {
        if self.editing.is_some() {
            return true;
        }
        self.picked_model()
            .is_none_or(|m| m.reasoning.is_some() || m.supports(ModelParam::Reasoning))
    }

    /// The steps that apply to the draft, in order.
    pub(crate) fn plan(&self) -> Vec<Step> {
        let mut steps = Vec::new();
        if self.editing.is_none() {
            steps.push(Step::Provider);
        }
        steps.extend([Step::Connection, Step::Model]);
        if self.kind.is_some() && self.reasoning_applies() {
            steps.push(Step::Reasoning);
        }
        if self.is_openrouter() {
            steps.push(Step::Routing);
        }
        steps.extend([Step::Name, Step::Review]);
        steps
    }

    /// The step on screen.
    pub(crate) fn current_step(&self) -> Step {
        self.steps
            .get(self.flow.current())
            .copied()
            .unwrap_or(Step::Review)
    }

    /// Whether a submission is running, failed or done.
    pub(crate) fn submitting(&self) -> bool {
        !self.flow.submission.phases().is_empty()
            || matches!(self.flow.submission, Submission::Done)
    }

    /// Rebuilds the flow when the applicable steps changed, keeping the
    /// current step. Does nothing while a submission is under way.
    pub(crate) fn sync(&mut self) {
        if !self.wizard || self.submitting() {
            return;
        }
        let plan = self.plan();
        if plan == self.steps {
            return;
        }
        let current = self.steps.get(self.flow.current()).copied();
        let titles: Vec<&'static str> = plan.iter().map(|s| s.title()).collect();
        let mut flow = Flow::new(&titles);
        let index = current
            .and_then(|step| plan.iter().position(|s| *s == step))
            .unwrap_or_else(|| self.flow.current());
        flow.show(index);
        flow.touch();
        self.flow = flow;
        self.steps = plan;
    }

    /// The catalogue model picked, if the model field still holds it.
    pub(crate) fn picked_model(&self) -> Option<&ModelView> {
        self.picked.as_ref().filter(|m| m.id == self.model.trim())
    }

    /// A profile name for the model: its last path segment.
    pub(crate) fn derived_name(&self) -> String {
        let model = self.model.trim();
        let name = model.rsplit('/').next().unwrap_or(model);
        name.chars()
            .scan(0, |len, c| {
                *len += c.len_utf8();
                (*len <= MAX_PROFILE_NAME).then_some(c)
            })
            .collect()
    }

    /// The text the catalogue is searched for on this step.
    pub(crate) fn search_text(&self) -> &str {
        if self.current_step() == Step::Routing {
            &self.fallback_query
        } else {
            &self.query
        }
    }

    /// The parameters to send: reasoning stays at the default when the
    /// model has none to choose.
    pub(crate) fn effective_params(&self) -> ParamsDraft {
        let mut params = self.params.clone();
        if !self.reasoning_applies() {
            params.mode = ReasoningMode::Default;
            params.hidden = false;
        }
        params
    }
}
