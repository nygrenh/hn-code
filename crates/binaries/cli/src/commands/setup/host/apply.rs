//! The final step: the changes the wizard collected.
use crate::prelude::*;

use client_state::view::{ContextWindow, LocalModelView, Mode, ModelView};
use tokio::sync::mpsc::UnboundedSender;
use tui_wizard::{Answers, Done, PhaseState};

use super::{SetupHost, send};
use crate::commands::setup::driver::Update;
use crate::commands::setup::facts::{NewProfile, NewSession, PolicyChange, Timeout};
use crate::commands::setup::flow::model::{fallback_ids, is_local, is_openai, reasoning_choice};
use crate::commands::setup::flow::project::check_path;
use crate::commands::setup::flow::{ApplyPhase, Kind};
use crate::commands::setup::ops::Ops;

/// The model id of a profile: picked from the catalogue or typed.
pub(super) fn model_id(answers: &Answers) -> Option<String> {
    answers
        .choice("model")
        .or_else(|| answers.text("model_id"))
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty())
}

fn mode_of(key: &str) -> Result<Mode, Error> {
    match key {
        "ask" => Ok(Mode::Ask),
        "plan" => Ok(Mode::Plan),
        "agent" => Ok(Mode::Agent),
        _ => Err(cli_err!(Usage, "choose a supported session mode")),
    }
}

impl<O: Ops> SetupHost<O> {
    /// What exists on the master because of this wizard.
    pub(super) fn made(&self) -> Vec<String> {
        let created = &self.created;
        let mut made = Vec::new();
        if self.started {
            made.push("the hn-code server was started".to_owned());
        }
        if self.paired {
            made.push("this device is connected to the server".to_owned());
        }
        if let Some(name) = &created.device {
            made.push(format!("this device is named {name}"));
        }
        if let Some(profile) = &created.profile {
            made.push(format!("model \"{}\" saved", profile.name));
        }
        if let Some(project) = &created.project {
            made.push(format!("project \"{}\" added", project.name));
        }
        if created.session.is_some() {
            made.push("session created".to_owned());
        }
        if created.invite.is_some() {
            made.push("connection link created".to_owned());
        }
        if created.policy {
            made.push("session settings changed".to_owned());
        }
        made
    }

    pub(super) async fn apply(
        &mut self,
        from: usize,
        answers: &Answers,
        tx: &UnboundedSender<Update>,
    ) {
        let phases = self.apply.clone();
        if let Err(message) = self.reachable().await {
            send(
                tx,
                Update::Phase("apply", from, PhaseState::Failed(message)),
            );
            return;
        }
        for (index, phase) in phases.iter().copied().enumerate().skip(from) {
            send(tx, Update::Phase("apply", index, PhaseState::Running));
            if let Err(error) = self.apply_one(phase, answers).await {
                let message = error.message().to_owned();
                let field = match (phase, error.kind()) {
                    (ApplyPhase::Profile, ErrorKind::Rejected | ErrorKind::Conflict) => {
                        Some("name")
                    }
                    (ApplyPhase::Project, ErrorKind::Rejected | ErrorKind::Usage) => {
                        Some("project_path")
                    }
                    _ => None,
                };
                send(
                    tx,
                    match field {
                        Some(id) => Update::Reject(id, message),
                        None => Update::Phase("apply", index, PhaseState::Failed(message)),
                    },
                );
                return;
            }
            if index + 1 == phases.len() {
                send(tx, Update::Finish("done", self.done()));
            }
            send(tx, Update::Phase("apply", index, PhaseState::Done));
        }
    }

    /// Checks the server still answers before changing anything. A local server
    /// that stopped is started on the user's next Enter; a remote one is only reported.
    async fn reachable(&mut self) -> Result<(), String> {
        if self.apply.is_empty() || self.ops.probe().await.is_ok() {
            self.restart_offered = false;
            return Ok(());
        }
        let local = self.facts.as_ref().is_some_and(|facts| facts.local);
        if !local {
            return Err("The hn-code server could not be reached. Check that it is running and your network, then press Enter to try again.".to_owned());
        }
        if !self.restart_offered {
            self.restart_offered = true;
            return Err("The hn-code server on this computer is not running. Press Enter to start it and try again.".to_owned());
        }
        let key = match (&self.master_key, &self.facts) {
            (Some(key), _) => key.clone(),
            (None, Some(facts)) => facts.master.to_string(),
            (None, None) => return Err("The hn-code server is not connected.".to_owned()),
        };
        self.ops
            .start_local(false)
            .await
            .map_err(|error| error.message().to_owned())?;
        self.started = true;
        self.ops
            .open(&key)
            .await
            .map_err(|error| error.message().to_owned())?;
        self.restart_offered = false;
        Ok(())
    }

    async fn apply_one(&mut self, phase: ApplyPhase, answers: &Answers) -> Result<(), Error> {
        match phase {
            ApplyPhase::Device => {
                let name = answers.text("device").unwrap_or_default().trim().to_owned();
                if self.created.device.as_deref() != Some(&name) {
                    self.ops.rename_device(&name).await?;
                    self.created.device = Some(name);
                }
            }
            ApplyPhase::Profile => {
                if self.created.profile.is_none() {
                    let profile = self.new_profile(answers)?;
                    self.created.profile = Some(self.ops.add_profile(&profile).await?);
                }
                if is_local(answers) {
                    let profile = self.created.profile.as_ref().ok_or_else(|| {
                        cli_err!(Runtime, "the local model profile was not saved")
                    })?;
                    if !self.ops.verify_local_profile(profile).await? {
                        return Err(cli_err!(
                            Rejected,
                            "the saved local profile could not verify its configured model"
                        ));
                    }
                }
            }
            ApplyPhase::Project if self.created.project.is_none() => {
                let local = self.facts.as_ref().is_some_and(|facts| facts.local);
                let raw = answers.text("project_path").unwrap_or_default().trim();
                let path = check_path(raw, local).map_err(|message| cli_err!(Usage, message))?;
                let name = answers.text("project_name").unwrap_or_default().trim();
                self.created.project = Some(self.ops.register_project(name, &path).await?);
            }
            ApplyPhase::Session if self.created.session.is_none() => {
                let session = self.new_session(answers)?;
                self.created.session = Some(self.ops.create_session(&session).await?);
            }
            ApplyPhase::Invite if self.created.invite.is_none() => {
                let label = answers.text("invite_label").unwrap_or_default().trim();
                let ttl = answers
                    .choice("invite_lifetime")
                    .and_then(|seconds| seconds.parse().ok())
                    .unwrap_or(600);
                self.created.invite = Some(self.ops.create_invite(label, ttl).await?);
            }
            ApplyPhase::Policy if !self.created.policy => {
                let change = self.policy_change(answers)?;
                self.ops.set_policy(change).await?;
                self.created.policy = true;
            }
            _ => {}
        }
        Ok(())
    }

    fn new_profile(&self, answers: &Answers) -> Result<NewProfile, Error> {
        let model = model_id(answers).ok_or_else(|| cli_err!(Usage, "no model is chosen"))?;
        let openrouter = !is_openai(answers);
        let context_window = self.context_window(answers, &model);
        Ok(NewProfile {
            name: answers.text("name").unwrap_or_default().trim().to_owned(),
            openrouter,
            base_url: answers
                .text("base_url")
                .map(str::trim)
                .filter(|url| !url.is_empty() && !openrouter)
                .map(str::to_owned),
            model,
            context_window,
            reasoning: reasoning_choice(answers.choice("reasoning").unwrap_or("default")),
            fallbacks: answers
                .text("fallbacks")
                .map(fallback_ids)
                .unwrap_or_default(),
            deny_data_collection: answers.flag("privacy").unwrap_or(false),
            key: answers
                .secret(if is_local(answers) {
                    "local_key"
                } else {
                    "key"
                })
                .filter(|key| !key.is_empty())
                .map(|key| key.expose().trim().to_owned()),
        })
    }

    /// The size the catalogue lists for `model`, or the one its server reports if accepted.
    fn context_window(&self, answers: &Answers, model: &str) -> Option<ContextWindow> {
        if !is_openai(answers) {
            return self
                .shared
                .models
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .find(|listed| listed.id == model)
                .and_then(ModelView::context_window);
        }
        if answers.flag("use_context") != Some(true) {
            return None;
        }
        self.shared
            .local_models
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|reported| reported.id == model)
            .and_then(LocalModelView::context_window)
    }

    fn new_session(&self, answers: &Answers) -> Result<NewSession, Error> {
        let facts = self.facts.as_ref();
        let project = match &self.created.project {
            Some(project) => project.id,
            None => answers
                .choice("session_project")
                .and_then(|key| facts?.projects.iter().find(|row| row.id.to_string() == key))
                .map(|row| row.id)
                .ok_or_else(|| cli_err!(Usage, "no project is chosen"))?,
        };
        let profile = match &self.created.profile {
            Some(profile) => Some(profile.id),
            None => answers
                .choice("session_profile")
                .and_then(|key| facts?.profiles.iter().find(|row| row.id.to_string() == key))
                .map(|row| row.id),
        };
        let title = answers
            .text("title")
            .map(str::trim)
            .filter(|t| !t.is_empty());
        Ok(NewSession {
            project,
            title: title.map(str::to_owned),
            mode: mode_of(answers.choice("mode").unwrap_or("agent"))?,
            profile,
        })
    }

    fn policy_change(&self, answers: &Answers) -> Result<PolicyChange, Error> {
        let facts = self.facts.as_ref();
        let session = answers
            .choice("policy_session")
            .and_then(|key| facts?.sessions.iter().find(|row| row.id.to_string() == key))
            .map(|row| row.id)
            .ok_or_else(|| cli_err!(Usage, "no session is chosen"))?;
        let profile = answers
            .choice("policy_model")
            .filter(|key| *key != "keep")
            .and_then(|key| facts?.profiles.iter().find(|row| row.id.to_string() == key))
            .map(|row| row.id);
        let mode = answers
            .choice("policy_mode")
            .filter(|key| *key != "keep")
            .map(mode_of)
            .transpose()?;
        let timeout = match answers.choice("policy_timeout") {
            Some("none") => Timeout::Unlimited,
            Some(seconds) => seconds.parse().map_or(Timeout::Keep, Timeout::Seconds),
            None => Timeout::Keep,
        };
        Ok(PolicyChange {
            session,
            mode,
            profile,
            timeout,
        })
    }

    /// The final screen, from what was created.
    pub(super) fn done(&self) -> Done {
        let made = self.made();
        let lines = |mut done: Done, lines: &[&str]| {
            for line in lines {
                done = done.line(line);
            }
            done
        };
        match self.kind {
            Kind::Invite => lines(
                Done::new("The connection link is ready"),
                &[
                    "On the other device run `hn-code setup`, choose to connect to a hn-code server on another computer, and paste the link.",
                    "It works once and expires soon. Keep it private.",
                    "",
                    "Press Enter and the link is printed below, ready to copy.",
                ],
            ),
            Kind::Policy if !self.created.policy => lines(
                Done::new("Nothing changed"),
                &["Every setting was left as it is."],
            ),
            Kind::Policy => lines(
                Done::new("Session settings changed"),
                &["They apply before your next message."],
            ),
            Kind::Profile => lines(
                Done::new("Your model is saved"),
                &["Next: `hn-code sessions setup` starts a session with it."],
            ),
            Kind::Project | Kind::Session | Kind::FirstRun => {
                let mut done = Done::new(if made.is_empty() {
                    "Everything is already set up"
                } else {
                    "hn-code is ready"
                });
                for item in &made {
                    done = done.line(&format!("- {item}"));
                }
                if !made.is_empty() {
                    done = done.line("");
                }
                if self.opens_chat {
                    done.line("Press Enter to open the chat.")
                } else {
                    done.line("Run `hn-code` to start chatting.")
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_wizard_mode_is_rejected() {
        let error = mode_of("future-mode").unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Usage);
    }
}
