//! Does the work behind the wizard's effects: connecting, the catalogue, the final changes.
use crate::prelude::*;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use std::sync::PoisonError;

use tokio::sync::mpsc::UnboundedSender;
use tui_wizard::{Answers, Effect, PhaseState, SelectItem};
use zeroize::Zeroizing;

use super::driver::{Host, Update};
use super::facts::{Facts, PolicyFacts, ProfileRow, ProjectRow, SessionLite};
use super::flow::model::{self, is_local, sort as models_sort};
use super::flow::policy::mode_label;
use super::flow::{ApplyPhase, ConnectPhase, Context, Kind, MasterChoice, Shared, plan};
use super::ops::Ops;
use crate::args::ProviderArg;

mod apply;

/// Pages read from a catalogue at most.
const MAX_PAGES: usize = 30;

/// What the wizard has created on the master so far.
#[derive(Debug, Default)]
pub(super) struct Created {
    pub(super) device: Option<String>,
    pub(super) profile: Option<ProfileRow>,
    pub(super) project: Option<ProjectRow>,
    pub(super) session: Option<SessionLite>,
    pub(super) invite: Option<Zeroizing<String>>,
    pub(super) policy: bool,
}

/// The host of every interactive wizard.
pub(super) struct SetupHost<O: Ops> {
    pub(super) ops: O,
    pub(super) kind: Kind,
    masters: Vec<MasterChoice>,
    shared: Arc<Shared>,
    device_default: String,
    pub(super) facts: Option<Facts>,
    link: Option<Zeroizing<String>>,
    master_key: Option<String>,
    connect: Vec<ConnectPhase>,
    pub(super) apply: Vec<ApplyPhase>,
    pub(super) policy: Option<PolicyFacts>,
    pub(super) created: Created,
    preselect: Option<String>,
    started: bool,
    paired: bool,
    opens_chat: bool,
    restart_offered: bool,
}

impl<O: Ops> SetupHost<O> {
    pub(super) fn new(
        ops: O,
        kind: Kind,
        masters: Vec<MasterChoice>,
        shared: Arc<Shared>,
        device_default: String,
    ) -> Self {
        Self {
            ops,
            kind,
            masters,
            shared,
            device_default,
            facts: None,
            link: None,
            master_key: None,
            connect: vec![ConnectPhase::Check],
            apply: Vec::new(),
            policy: None,
            created: Created::default(),
            preselect: None,
            started: false,
            paired: false,
            opens_chat: false,
            restart_offered: false,
        }
    }

    /// The finished wizard hands over to the chat, and its last screen says so.
    pub(super) const fn set_opens_chat(&mut self, opens_chat: bool) {
        self.opens_chat = opens_chat;
    }

    /// Starts the policy wizard on this session.
    pub(super) fn preselect_session(&mut self, session: Option<String>) {
        self.preselect = session;
    }

    /// The link a finished invite wizard created.
    pub(super) fn invite_link(&self) -> Option<&str> {
        self.created.invite.as_deref().map(String::as_str)
    }

    /// Phase lists for the current answers.
    fn sync(&mut self, answers: &Answers, tx: &UnboundedSender<Update>, with_connect: bool) {
        let models = self
            .shared
            .models
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let local_models = self
            .shared
            .local_models
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let context = Context {
            kind: self.kind,
            masters: &self.masters,
            facts: self.facts.as_ref(),
            models: &models,
            local_models: &local_models,
            repo: None,
        };
        let result = plan(&context, answers);
        let has_key = answers
            .secret("local_key")
            .or_else(|| answers.secret("key"))
            .is_some_and(|key| !key.is_empty());
        self.apply = result.apply;
        let labels = self
            .apply
            .iter()
            .map(|phase| phase.label(has_key))
            .collect();
        send(tx, Update::Phases("apply", labels));
        if self.apply.is_empty() {
            send(tx, Update::Finish("done", self.done()));
        }
        if with_connect {
            let labels = result.connect.iter().map(|phase| phase.label().to_owned());
            send(tx, Update::Phases("connect", labels.collect()));
            self.connect = result.connect;
        }
    }

    async fn connect(&mut self, from: usize, answers: &Answers, tx: &UnboundedSender<Update>) {
        for (index, phase) in self.connect.clone().into_iter().enumerate().skip(from) {
            send(tx, Update::Phase("connect", index, PhaseState::Running));
            let result = match phase {
                ConnectPhase::Start => self.start().await,
                ConnectPhase::Pair => self.pair(answers).await,
                ConnectPhase::Check => self.check(answers, tx).await,
            };
            let state = match result {
                Ok(()) => PhaseState::Done,
                Err(error) => PhaseState::Failed(error.message().to_owned()),
            };
            let failed = matches!(state, PhaseState::Failed(_));
            send(tx, Update::Phase("connect", index, state));
            if failed {
                return;
            }
        }
    }

    async fn start(&mut self) -> Result<(), Error> {
        let invite = self.connect.contains(&ConnectPhase::Pair);
        self.link = self.ops.start_local(invite).await?;
        self.started = true;
        Ok(())
    }

    async fn pair(&mut self, answers: &Answers) -> Result<(), Error> {
        let link = match answers.secret("link") {
            Some(link) if answers.choice("master") == Some("new-remote") => {
                Zeroizing::new(link.expose().trim().to_owned())
            }
            _ => self
                .link
                .clone()
                .ok_or_else(|| cli_err!(Runtime, "there is no connection link to pair with"))?,
        };
        let name = self.device_default.clone();
        self.master_key = Some(self.ops.pair(&link, &name).await?);
        self.paired = true;
        Ok(())
    }

    async fn check(
        &mut self,
        answers: &Answers,
        tx: &UnboundedSender<Update>,
    ) -> Result<(), Error> {
        let key = match (&self.master_key, answers.choice("master")) {
            (Some(key), _) => key.clone(),
            (None, Some(key)) => key.to_owned(),
            (None, None) => return Err(cli_err!(Usage, "no hn-code server is chosen")),
        };
        let facts = self.ops.open(&key).await?;
        if self.kind == Kind::Policy && facts.sessions.is_empty() {
            return Err(cli_err!(
                Usage,
                "there are no sessions yet; run `hn-code setup` first"
            ));
        }
        self.shared.local.store(facts.local, Ordering::Relaxed);
        *self
            .shared
            .profile_names
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            facts.profiles.iter().map(|row| row.name.clone()).collect();
        send(tx, Update::Items("session_project", project_items(&facts)));
        send(
            tx,
            Update::Items("session_profile", profile_items(&facts, false)),
        );
        if let Some(first) = facts.profiles.first() {
            send(tx, Update::Default("session_profile", first.id.to_string()));
        }
        send(
            tx,
            Update::Items("policy_model", profile_items(&facts, true)),
        );
        send(tx, Update::Items("policy_session", session_items(&facts)));
        if let Some(session) = &self.preselect {
            send(tx, Update::Default("policy_session", session.clone()));
        }
        if !facts.device_name.is_empty() {
            send(tx, Update::Text("device", facts.device_name.clone()));
        }
        *self
            .shared
            .facts
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(facts.clone());
        let only = match facts.sessions.as_slice() {
            [only] => Some(only.id.to_string()),
            _ => None,
        };
        self.facts = Some(facts);
        if self.kind == Kind::Policy
            && let Some(key) = self.preselect.clone().or(only)
        {
            self.policy_chosen(&key, tx).await;
        }
        self.sync(answers, tx, false);
        Ok(())
    }

    async fn load(&mut self, answers: &Answers, tx: &UnboundedSender<Update>) {
        if is_local(answers) {
            return;
        }
        let mut after = None;
        self.shared
            .models
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        for page_number in 0..MAX_PAGES {
            let page = match self
                .ops
                .catalogue(ProviderArg::OpenRouter, after.take())
                .await
            {
                Ok(page) => page,
                Err(error) => {
                    send(
                        tx,
                        Update::LoadFailed(
                            "model",
                            format!(
                                "The model list could not be loaded ({}). You can still type a model id.",
                                error.message()
                            ),
                        ),
                    );
                    return;
                }
            };
            {
                let mut models = self
                    .shared
                    .models
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if page.reset {
                    models.clear();
                }
                models.extend(page.models);
            }
            let more = page.next.is_some() && page_number + 1 < MAX_PAGES;
            if !more {
                break;
            }
            after = page.next;
        }
        let rows = {
            let mut models = self
                .shared
                .models
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            models_sort(&mut models);
            model::rows(&models)
        };
        send(tx, Update::MoreRows("model", rows, false));
    }

    async fn answered(&mut self, id: &str, answers: &Answers, tx: &UnboundedSender<Update>) {
        if is_local(answers) && id == "local_key" {
            self.probe_local(answers, id, tx).await;
        }
        if id == "policy_session"
            && let Some(key) = answers.choice("policy_session")
        {
            self.policy_chosen(key, tx).await;
        }
        self.sync(answers, tx, id == "master");
    }

    async fn probe_local(
        &mut self,
        answers: &Answers,
        changed: &str,
        tx: &UnboundedSender<Update>,
    ) {
        let Some(_facts) = self.facts.as_ref() else {
            return;
        };
        let base_url = answers
            .text("base_url")
            .filter(|url| !url.trim().is_empty())
            .unwrap_or(client_state::view::NINFER_LOCAL_BASE_URL);
        *self
            .shared
            .local_models
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Vec::new();
        send(tx, Update::Rows("model", Vec::new()));
        let secret = answers.secret("local_key").filter(|key| !key.is_empty());
        match self
            .ops
            .probe_local(base_url, secret.map(|key| key.expose().trim()))
            .await
        {
            Ok(result) if result.status == client_state::view::LocalModelListStatus::Listed => {
                let mut models = result.models;
                models.sort_by(|left, right| left.id.cmp(&right.id));
                let rows = models
                    .iter()
                    .map(|model| tui_wizard::SearchRow {
                        key: model.id.clone(),
                        cells: vec![
                            model.id.clone(),
                            model
                                .context_window_tokens
                                .map_or_else(String::new, model::context),
                            String::new(),
                            String::new(),
                        ],
                    })
                    .collect();
                *self
                    .shared
                    .local_models
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = models;
                send(tx, Update::Rows("model", rows));
                let single = self
                    .shared
                    .local_models
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if let [model] = single.as_slice() {
                    send(tx, Update::Default("model", model.id.clone()));
                }
            }
            Ok(result) => {
                let message = match result.status {
                    client_state::view::LocalModelListStatus::AuthenticationFailed => {
                        "The server needs an API key. Enter or correct it and try again."
                    }
                    client_state::view::LocalModelListStatus::Unsupported => {
                        "This address does not support OpenAI-compatible model discovery."
                    }
                    client_state::view::LocalModelListStatus::Unavailable => {
                        "The local model server could not be reached. Check the address and try again."
                    }
                    client_state::view::LocalModelListStatus::InvalidResponse => {
                        "The local model server returned an invalid model list."
                    }
                    client_state::view::LocalModelListStatus::TimedOut => {
                        "The local model server did not answer in time."
                    }
                    client_state::view::LocalModelListStatus::RateLimited => {
                        "The local model server is rate limiting requests. Try again shortly."
                    }
                    client_state::view::LocalModelListStatus::Listed => return,
                    client_state::view::LocalModelListStatus::Unknown(_) => {
                        "The local model server returned an unknown discovery status."
                    }
                };
                if result.status == client_state::view::LocalModelListStatus::AuthenticationFailed
                    && changed == "local_key"
                {
                    send(tx, Update::Reject("local_key", message.to_owned()));
                } else {
                    send(tx, Update::LoadFailed("model", message.to_owned()));
                }
            }
            Err(error) => send(
                tx,
                Update::LoadFailed(
                    "model",
                    format!("Model discovery failed ({}).", error.message()),
                ),
            ),
        }
    }

    async fn policy_chosen(&mut self, key: &str, tx: &UnboundedSender<Update>) {
        let Some(facts) = &self.facts else { return };
        let Some(session) = facts
            .sessions
            .iter()
            .find(|row| row.id.to_string() == key)
            .cloned()
        else {
            return;
        };
        match self.ops.policy_facts(&session).await {
            Ok(current) => {
                let mode = client_present::mode(current.mode).headline;
                let mut items = vec![SelectItem::new("keep", &format!("Keep as it is ({mode})"))];
                items.extend(
                    ["agent", "plan", "ask"].map(|key| SelectItem::new(key, mode_label(key))),
                );
                send(tx, Update::Items("policy_mode", items));
                send(tx, Update::Default("policy_mode", "keep".to_owned()));
                let facts = self.facts.as_ref();
                let current_model = current
                    .profile
                    .and_then(|id| facts?.profiles.iter().find(|row| row.id == id))
                    .map_or("none", |row| row.name.as_str());
                let mut models = vec![SelectItem::new(
                    "keep",
                    &format!("Keep as it is ({current_model})"),
                )];
                models.extend(
                    facts
                        .into_iter()
                        .flat_map(|facts| profile_items(facts, false)),
                );
                send(tx, Update::Items("policy_model", models));
                self.policy = Some(current);
            }
            Err(error) => send(
                tx,
                Update::Reject("policy_session", error.message().to_owned()),
            ),
        }
    }

    /// Words for the cancel prompt.
    pub(super) fn note(&self) -> String {
        let made = self.made();
        if made.is_empty() {
            "Nothing has been changed yet.".to_owned()
        } else {
            format!("Already done: {}. That stays as it is.", made.join(", "))
        }
    }
}

impl<O: Ops> Host for SetupHost<O> {
    async fn run(&mut self, effect: Effect, answers: Answers, tx: &UnboundedSender<Update>) {
        match effect {
            Effect::Run { step, from } if step.as_str() == "connect" => {
                self.connect(from, &answers, tx).await;
            }
            Effect::Run { step, from } if step.as_str() == "apply" => {
                self.apply(from, &answers, tx).await;
            }
            Effect::Load(_) => self.load(&answers, tx).await,
            Effect::Answered(id) => self.answered(id.as_str(), &answers, tx).await,
            _ => {}
        }
    }

    fn cancel_note(&self) -> String {
        self.note()
    }
}

pub(super) fn send(tx: &UnboundedSender<Update>, update: Update) {
    // The receiver lives as long as the work; a closed channel means the wizard ended.
    match tx.send(update) {
        Ok(()) | Err(_) => {}
    }
}

fn project_items(facts: &Facts) -> Vec<SelectItem> {
    facts
        .projects
        .iter()
        .map(|row| SelectItem::new(&row.id.to_string(), &row.name).describe(&row.path))
        .collect()
}

fn profile_items(facts: &Facts, keep: bool) -> Vec<SelectItem> {
    let mut items = Vec::new();
    if keep {
        items.push(SelectItem::new("keep", "Keep as it is"));
    }
    items.extend(facts.profiles.iter().map(|row| {
        let item = SelectItem::new(&row.id.to_string(), &row.name);
        if row.model == row.name {
            item
        } else {
            item.describe(&row.model)
        }
    }));
    items
}

fn session_items(facts: &Facts) -> Vec<SelectItem> {
    facts
        .sessions
        .iter()
        .map(|row| {
            let title = if row.title.trim().is_empty() {
                "Untitled session"
            } else {
                row.title.trim()
            };
            let project = facts
                .projects
                .iter()
                .find(|project| project.id == row.project)
                .map_or("", |project| project.name.as_str());
            SelectItem::new(&row.id.to_string(), title)
                .describe(&format!("{project} \u{b7} started {}", row.created))
        })
        .collect()
}
