//! The page's requests and their answers.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Instant;

use client_state::re_exports::{EnvironmentIdentity, ProjectId, SessionId};
use client_state::view::{
    ClientEvent, EnvironmentChange, Intent, IntentFailure, IntentId, IntentReply, IntentStatus, Q,
    ReadRequest,
};
use iced::Task;

use crate::app::{App, Message};

use super::{EnvironmentMsg, EnvironmentPage, Settings, Step};

/// Most recent sessions whose command rules an activation is compared with.
pub(super) const RULE_SESSIONS: usize = 8;

/// Which request an answer belongs to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asked {
    Read,
    Inspect,
    Change,
}

impl EnvironmentPage {
    fn asked(&self, id: IntentId) -> Option<Asked> {
        [
            (self.reading, Asked::Read),
            (self.inspecting, Asked::Inspect),
            (self.changing, Asked::Change),
        ]
        .into_iter()
        .find_map(|(sent, asked)| (sent == Some(id)).then_some(asked))
    }

    const fn ended(&mut self, asked: Asked) {
        match asked {
            Asked::Read => self.reading = None,
            Asked::Inspect => self.inspecting = None,
            Asked::Change => self.changing = None,
        }
    }
}

impl App {
    fn environment_open(&mut self, project: Q<ProjectId>) {
        if self.layers.environment().is_some() {
            return;
        }
        self.layers
            .set_environment(Some(EnvironmentPage::new(project)));
        self.environment_refresh();
    }

    pub(crate) fn environment_update(&mut self, message: EnvironmentMsg) -> Task<Message> {
        if let EnvironmentMsg::Open(project) = message {
            self.environment_open(project);
            return Task::none();
        }
        let Some(page) = self.layers.environment_mut() else {
            return Task::none();
        };
        if let EnvironmentMsg::Tick(now) = message {
            if page.watch.due(now) && page.reading.is_none() && !page.busy() {
                page.watch.asked(now);
                self.environment_read();
            }
            return Task::none();
        }
        if page.busy() {
            return Task::none();
        }
        let state = page.view.as_ref().and_then(|view| view.state.as_ref());
        match message {
            EnvironmentMsg::Open(_) | EnvironmentMsg::Tick(_) => {}
            EnvironmentMsg::Refresh => self.environment_refresh(),
            EnvironmentMsg::Back => {
                page.failure = None;
                page.step = Step::Overview;
            }
            EnvironmentMsg::Configure => {
                page.step = Step::Settings(Settings::new(state));
                return crate::wizard::focus_first();
            }
            EnvironmentMsg::Shell(text) => {
                if let Step::Settings(settings) = &mut page.step {
                    settings.shell = text;
                }
            }
            EnvironmentMsg::Inputs(text) => {
                if let Step::Settings(settings) = &mut page.step {
                    settings.inputs = text;
                }
            }
            EnvironmentMsg::SaveSettings => {
                if let Step::Settings(settings) = &page.step
                    && settings.complete()
                {
                    let change = settings.change();
                    self.environment_change(change);
                }
            }
            EnvironmentMsg::ReviewSource => {
                page.failure = None;
                page.step = Step::Source;
                self.environment_inspect();
            }
            EnvironmentMsg::Capture => {
                if let (Step::Source, Some(Ok(source)), None) =
                    (&page.step, &page.inspected, page.inspecting)
                {
                    let source = source.source;
                    self.environment_change(EnvironmentChange::Capture { source });
                }
            }
            EnvironmentMsg::CancelCapture => {
                self.environment_change(EnvironmentChange::CancelCapture);
            }
            EnvironmentMsg::ReviewCapture(identity, stale) => {
                page.failure = None;
                page.step = Step::Capture(identity, stale);
                self.environment_rules_read();
            }
            EnvironmentMsg::Activate => {
                if let Step::Capture(identity, stale) = page.step {
                    self.environment_change(EnvironmentChange::Activate { identity, stale });
                }
            }
            EnvironmentMsg::AskClear => {
                page.failure = None;
                page.step = Step::Clear;
                self.environment_rules_read();
            }
            EnvironmentMsg::Clear => {
                if let (Step::Clear, Some(state)) = (&page.step, state) {
                    let expected_revision = state.revision;
                    self.environment_change(EnvironmentChange::Clear { expected_revision });
                }
            }
        }
        Task::none()
    }

    fn environment_refresh(&mut self) {
        self.environment_read();
        self.environment_inspect();
    }

    fn environment_read(&mut self) {
        let Some(project) = self.layers.environment().map(|page| page.project) else {
            return;
        };
        let asked = self.submit_id(Intent::Read(ReadRequest::GetProjectEnvironment(project)));
        if let Some(page) = self.layers.environment_mut() {
            page.reading = asked;
            page.failure = asked.is_none().then_some(IntentFailure::NotConnected);
        }
    }

    /// Reads what a capture would use; needs a configuration.
    fn environment_inspect(&mut self) {
        let Some(page) = self.layers.environment() else {
            return;
        };
        if page.view.as_ref().is_none_or(|view| view.state.is_none()) {
            return;
        }
        let read = ReadRequest::InspectEnvironment(page.project);
        let asked = self.submit_id(Intent::Read(read));
        if let Some(page) = self.layers.environment_mut() {
            page.inspecting = asked;
            page.inspected = asked.is_none().then_some(Err(IntentFailure::NotConnected));
        }
    }

    fn environment_change(&mut self, change: EnvironmentChange) {
        let Some(project) = self.layers.environment().map(|page| page.project) else {
            return;
        };
        let asked = self.submit_id(Intent::ChangeEnvironment { project, change });
        if let Some(page) = self.layers.environment_mut() {
            // An answer to an older read must not replace the change's own.
            page.reading = None;
            page.changing = asked;
            page.failure = asked.is_none().then_some(IntentFailure::NotConnected);
        }
    }

    /// The sessions of `project` whose command rules are compared with an environment.
    pub(super) fn environment_sessions(
        &self,
        project: Q<ProjectId>,
    ) -> impl Iterator<Item = Q<SessionId>> {
        self.model
            .sessions_in(project)
            .filter(|row| !row.archived && !row.unavailable)
            .take(RULE_SESSIONS)
            .map(|row| row.id)
    }

    /// Reads the command rules an activation or a clear leaves behind.
    fn environment_rules_read(&mut self) {
        let Some(project) = self.layers.environment().map(|page| page.project) else {
            return;
        };
        let sessions: Vec<_> = self.environment_sessions(project).collect();
        for session in sessions {
            self.submit(Intent::Read(ReadRequest::GetSession(session)));
        }
    }

    /// Routes an answer to the page; false when it asked nothing with this id.
    pub(crate) fn environment_event(&mut self, event: &ClientEvent) -> bool {
        let ClientEvent::Intent { id, status, .. } = event else {
            return false;
        };
        let Some(page) = self.layers.environment_mut() else {
            return false;
        };
        let Some(asked) = page.asked(*id) else {
            return false;
        };
        let answer = match status {
            IntentStatus::Queued => return true,
            IntentStatus::Completed(reply) => Ok(reply),
            IntentStatus::Failed(failure) => Err(failure.clone()),
            IntentStatus::Conflict(problem) => Err(IntentFailure::Conflict(problem.clone())),
            IntentStatus::Uncertain => Err(IntentFailure::Abandoned),
        };
        page.ended(asked);
        match (asked, answer) {
            (Asked::Inspect, Ok(IntentReply::EnvironmentSource(source))) => {
                page.inspected = Some(Ok((**source).clone()));
            }
            (Asked::Inspect, Err(failure)) => page.inspected = Some(Err(failure)),
            (Asked::Read | Asked::Change, Ok(IntentReply::ProjectEnvironment(view))) => {
                let first = page.view.is_none();
                let sources = |view: &client_state::view::ProjectEnvironmentView| {
                    let state = view.state.as_ref()?;
                    Some((state.shell.clone(), state.inputs.clone()))
                };
                let configured = page.view.as_ref().and_then(sources) != sources(view);
                page.watch.answered(view, Instant::now());
                page.view = Some((**view).clone());
                if asked == Asked::Change {
                    page.step = Step::Overview;
                    page.failure = None;
                }
                if first || configured {
                    self.environment_inspect();
                }
            }
            (_, Ok(_)) => page.failure = Some(IntentFailure::MalformedResponse),
            (_, Err(failure)) => {
                page.failure = Some(failure);
                // What was refused may rest on an old state.
                if asked == Asked::Change {
                    self.environment_read_quietly();
                }
            }
        }
        true
    }

    /// Reads the state again and keeps the failure that is shown.
    fn environment_read_quietly(&mut self) {
        let failure = self
            .layers
            .environment_mut()
            .and_then(|page| page.failure.take());
        self.environment_read();
        if let Some(page) = self.layers.environment_mut() {
            page.failure = failure.or(page.failure.take());
        }
    }

    /// Reads again when the project list shows a change made elsewhere.
    pub(crate) fn environment_snapshot(&mut self) {
        let Some(page) = self.layers.environment() else {
            return;
        };
        let listed = self
            .model
            .list
            .projects
            .iter()
            .find(|project| project.id == page.project)
            .and_then(|project| project.environment)
            .map(|environment| environment.revision);
        if listed == page.listed {
            return;
        }
        let known = page
            .view
            .as_ref()
            .and_then(|view| view.state.as_ref())
            .map(|state| state.revision);
        let read = page.view.is_some() && known != listed && page.reading.is_none();
        let read = read && !page.busy();
        if let Some(page) = self.layers.environment_mut() {
            page.listed = listed;
        }
        if read {
            self.environment_read_quietly();
        }
    }

    /// Nothing more is answered once the runtime stopped.
    pub(crate) fn environment_runtime_stopped(&mut self) {
        if let Some(page) = self.layers.environment_mut() {
            (page.reading, page.inspecting, page.changing) = (None, None, None);
            page.failure = Some(IntentFailure::NotConnected);
        }
    }

    /// What the commands of `session` run in; `None` is the baseline.
    pub(crate) fn active_environment(&self, session: Q<SessionId>) -> Option<EnvironmentIdentity> {
        let row = self.model.row(session)?;
        self.model.project_of(row)?.environment?.active
    }
}
