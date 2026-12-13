//! Which steps and phases apply, given the answers and what the master holds.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{LocalModelView, ModelView};
use tui_wizard::{Adjust, Answers, SelectItem};

use super::model::{is_local, is_openai, openai_reasoning_items, reasoning_items};
use super::project::name_from_path;
use super::{Kind, MasterChoice};
use crate::commands::setup::facts::Facts;

/// A phase of the connect step.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::commands::setup) enum ConnectPhase {
    Start,
    Pair,
    Check,
}

/// A phase of the final step.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::commands::setup) enum ApplyPhase {
    Device,
    Profile,
    Project,
    Session,
    Invite,
    Policy,
}

/// The phase lists the current answers imply.
#[derive(Debug)]
pub(in crate::commands::setup) struct Plan {
    pub(in crate::commands::setup) connect: Vec<ConnectPhase>,
    pub(in crate::commands::setup) apply: Vec<ApplyPhase>,
}

/// The inputs of [`adjusts`] and [`plan`] besides the answers.
pub(in crate::commands::setup) struct Context<'a> {
    pub(in crate::commands::setup) kind: Kind,
    pub(in crate::commands::setup) masters: &'a [MasterChoice],
    pub(in crate::commands::setup) facts: Option<&'a Facts>,
    pub(in crate::commands::setup) models: &'a [ModelView],
    pub(in crate::commands::setup) local_models: &'a [LocalModelView],
    /// The git repository the process runs in; the project folder's default.
    pub(in crate::commands::setup) repo: Option<&'a str>,
}

/// The thinking options of the chosen model, if it thinks.
pub(in crate::commands::setup) fn reasoning_offer(
    models: &[ModelView],
    answers: &Answers,
) -> Option<Vec<SelectItem>> {
    let id = answers
        .choice("model")
        .or_else(|| answers.text("model_id"))?
        .trim();
    if is_openai(answers) {
        Some(openai_reasoning_items())
    } else {
        models
            .iter()
            .find(|model| model.id == id)
            .and_then(|model| model.reasoning.as_ref())
            .map(reasoning_items)
    }
}

/// Skip flags, thinking options and suggested names for `answers`.
pub(in crate::commands::setup) fn adjusts(ctx: &Context<'_>, answers: &Answers) -> Vec<Adjust> {
    let groups = ctx.kind.groups();
    let facts = ctx.facts;
    let master = answers.choice("master");
    let chosen = ctx
        .masters
        .iter()
        .find(|choice| Some(choice.key.as_str()) == master);
    let model_on = groups.model.active(facts.map(|f| f.profiles.is_empty()));
    let project_on = groups.project.active(facts.map(|f| f.projects.is_empty()));
    let session_on = groups.session.active(facts.map(|f| f.sessions.is_empty()));
    let openai = is_openai(answers);
    let local = is_local(answers);
    let offer = reasoning_offer(ctx.models, answers);
    let local_context = answers
        .choice("model")
        .and_then(|id| ctx.local_models.iter().find(|model| model.id == id))
        .is_some_and(|model| model.context_window_tokens.is_some());
    let skips: [(&str, bool); 26] = [
        ("link", master != Some("new-remote")),
        (
            "start_local",
            !chosen.is_some_and(|choice| choice.local_down),
        ),
        ("provider", !model_on),
        ("name", !model_on),
        ("key", !(model_on && !local)),
        ("local_key", !(model_on && local)),
        ("base_url", !(model_on && openai)),
        ("model_id", !(model_on && openai && !local)),
        ("model", !(model_on && (!openai || local))),
        ("reasoning", !(model_on && offer.is_some())),
        ("use_context", !(model_on && local_context)),
        ("fallbacks", !(model_on && !openai)),
        ("privacy", !(model_on && !openai)),
        ("project_path", !project_on),
        ("project_name", !project_on),
        ("session_project", !(session_on && !project_on)),
        ("session_profile", !(session_on && !model_on)),
        ("mode", !session_on),
        ("title", !session_on),
        ("invite_label", ctx.kind != Kind::Invite),
        ("invite_lifetime", ctx.kind != Kind::Invite),
        ("policy_session", ctx.kind != Kind::Policy),
        ("policy_mode", ctx.kind != Kind::Policy),
        ("policy_model", ctx.kind != Kind::Policy),
        ("policy_timeout", ctx.kind != Kind::Policy),
        ("device", !groups.device),
    ];
    let mut adjusts: Vec<Adjust> = vec![Adjust::Total(facts.is_some() || ctx.kind == Kind::Invite)];
    adjusts.extend(
        skips
            .into_iter()
            .map(|(id, skipped)| Adjust::Skip(id.to_owned(), skipped)),
    );
    // With nothing to change the review has nothing to confirm.
    let idle = plan(ctx, answers).apply.is_empty();
    adjusts.push(Adjust::Skip("review".to_owned(), idle));
    if let Some(items) = offer {
        adjusts.push(Adjust::Items("reasoning".to_owned(), items));
    }
    if answers.text("name").is_none()
        && let Some(id) = answers.choice("model").or_else(|| answers.text("model_id"))
    {
        let short = id.trim().rsplit('/').next().unwrap_or_default();
        adjusts.push(Adjust::Text("name".to_owned(), short.to_owned()));
    }
    if local && answers.text("base_url").is_none() {
        adjusts.push(Adjust::Text(
            "base_url".to_owned(),
            client_state::view::NINFER_LOCAL_BASE_URL.to_owned(),
        ));
    }
    if answers.text("project_path").is_none()
        && facts.is_some_and(|f| f.local)
        && let Some(repo) = ctx.repo
    {
        adjusts.push(Adjust::Text("project_path".to_owned(), repo.to_owned()));
    }
    if answers.text("project_name").is_none()
        && let Some(path) = answers.text("project_path")
    {
        adjusts.push(Adjust::Text(
            "project_name".to_owned(),
            name_from_path(path),
        ));
    }
    adjusts
}

/// The connect and apply phases for `answers`.
pub(in crate::commands::setup) fn plan(ctx: &Context<'_>, answers: &Answers) -> Plan {
    let groups = ctx.kind.groups();
    let facts = ctx.facts;
    let master = answers.choice("master");
    let chosen = ctx
        .masters
        .iter()
        .find(|choice| Some(choice.key.as_str()) == master);
    let connect = match (master, chosen) {
        (Some("new-local"), _) => {
            vec![ConnectPhase::Start, ConnectPhase::Pair, ConnectPhase::Check]
        }
        (Some("new-remote"), _) => vec![ConnectPhase::Pair, ConnectPhase::Check],
        (_, Some(choice)) if choice.local_down => vec![ConnectPhase::Start, ConnectPhase::Check],
        _ => vec![ConnectPhase::Check],
    };
    let mut apply = Vec::new();
    let renamed = answers
        .text("device")
        .is_some_and(|name| facts.is_none_or(|f| f.device_name != name.trim()));
    if groups.device && renamed {
        apply.push(ApplyPhase::Device);
    }
    if groups.model.active(facts.map(|f| f.profiles.is_empty())) {
        apply.push(ApplyPhase::Profile);
    }
    if groups.project.active(facts.map(|f| f.projects.is_empty())) {
        apply.push(ApplyPhase::Project);
    }
    if groups.session.active(facts.map(|f| f.sessions.is_empty())) {
        apply.push(ApplyPhase::Session);
    }
    match ctx.kind {
        Kind::Invite => apply.push(ApplyPhase::Invite),
        Kind::Policy => {
            let changed = ["policy_mode", "policy_model", "policy_timeout"]
                .iter()
                .any(|id| answers.choice(id).is_some_and(|choice| choice != "keep"));
            if changed {
                apply.push(ApplyPhase::Policy);
            }
        }
        _ => {}
    }
    Plan { connect, apply }
}

impl ConnectPhase {
    pub(in crate::commands::setup) const fn label(self) -> &'static str {
        match self {
            Self::Start => "Start hn-code on this computer",
            Self::Pair => "Pair this device",
            Self::Check => "Check the connection",
        }
    }
}

impl ApplyPhase {
    pub(in crate::commands::setup) fn label(self, has_key: bool) -> String {
        match self {
            Self::Device => "Name this device",
            Self::Profile if has_key => "Save the model and its key",
            Self::Profile => "Save the model",
            Self::Project => "Register the project",
            Self::Session => "Create the session",
            Self::Invite => "Create the connection link",
            Self::Policy => "Apply your changes",
        }
        .to_owned()
    }
}
