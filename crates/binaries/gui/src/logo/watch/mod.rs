//! The one place that knows both the app model and the logo's states and cues.
use crate::prelude::*;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use client_logo::{Activity, Cue, Failure, SessionKey, State, Toggle, Trust};
use client_state::re_exports::{ApprovalId, SessionId};
use client_state::view::{Intent, Mutation, Q, SessionStatus};

use crate::app::{App, Message};
use crate::connection::{Busy, LocalAction};

mod derive;

/// How long a change may take to arrive and still count as the user's own.
const OWN_CHANGE: Duration = Duration::from_secs(10);

/// What must be remembered between snapshots to tell what happened.
#[derive(Debug, Default)]
pub(crate) struct Watch {
    /// Cues for the next observation.
    cues: Vec<Cue>,
    link: client_logo::Link,
    trust: HashMap<Q<SessionId>, Trust>,
    focused: Option<Q<SessionId>>,
    /// The approval on the line, and this device's answer to it.
    asked: Option<(Q<SessionId>, ApprovalId)>,
    own: Option<(ApprovalId, client_logo::Answer)>,
    /// Failures already reported, and those not yet looked at.
    reported: HashSet<(Q<SessionId>, u64)>,
    unseen: HashSet<(Q<SessionId>, u64)>,
    /// Changes the user asked for and the model has yet to show.
    expected: Vec<(Toggle, Instant)>,
    stopping: Option<Q<SessionId>>,
    /// Until when a focus change is the session the user just asked for.
    creating: Option<Instant>,
    dark: Option<bool>,
    /// Failures older than this run are old news.
    since_millis: i64,
}

impl Watch {
    pub(crate) fn launched() -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_millis());
        Self {
            cues: vec![Cue::Launched],
            since_millis: i64::try_from(now).unwrap_or(i64::MAX),
            ..Self::default()
        }
    }

    /// Notes what a message means before the model changes.
    pub(crate) fn message(&mut self, message: &Message, now: Instant) {
        if let Message::Catalog(crate::projects::CatalogMsg::PickMode(..)) = message {
            self.expect(Toggle::Mode, now);
        }
    }

    /// Notes an intent on its way to a master.
    pub(crate) fn intent(&mut self, intent: &Intent, now: Instant) {
        let Intent::Mutate(mutation) = intent else {
            return;
        };
        if let Mutation::Stop { session, .. } = mutation {
            self.stopping = Some(*session);
        } else if matches!(mutation, Mutation::CreateSession { .. }) {
            self.creating = Some(now + OWN_CHANGE);
        } else if matches!(mutation, Mutation::SetPolicy { .. }) {
            self.expect(Toggle::Trust, now);
            self.expect(Toggle::Mode, now);
        } else if let Mutation::RespondApproval {
            approval,
            decision,
            remember,
            ..
        } = mutation
        {
            self.own = Some((*approval, derive::decided(decision)));
            if remember.is_some() {
                self.expect(Toggle::Trust, now);
            }
        }
    }

    fn expect(&mut self, toggle: Toggle, now: Instant) {
        self.expected.retain(|(expected, _)| *expected != toggle);
        self.expected.push((toggle, now + OWN_CHANGE));
    }

    /// The state the model shows now, with what led to it.
    pub(crate) fn observe(&mut self, app: &App, now: Instant) -> (State, Vec<Cue>) {
        let mut cues = std::mem::take(&mut self.cues);
        let focus_moved = self.focused != app.active;
        if focus_moved {
            self.focused = app.active;
            self.expected.clear();
            if self.creating.take().is_some_and(|until| until > now) {
                cues.push(Cue::NewSession);
            }
        }
        self.link = derive::link(app, self.link);
        let pending = derive::oldest_approval(app);
        let asked = pending
            .as_ref()
            .map(|(session, approval, _)| (*session, *approval));
        if asked != self.asked
            && let Some(old) = std::mem::replace(&mut self.asked, asked)
        {
            let own = self.own.filter(|(id, _)| *id == old.1).map(|(_, a)| a);
            cues.extend(derive::resolved(app, old).or(own).map(Cue::Answered));
        }
        if let (Some(id), Some(trust)) = (app.active, derive::trust(app)) {
            self.trust.insert(id, trust);
        }
        cues.extend(self.failures(app));
        let trust = app
            .active
            .and_then(|id| self.trust.get(&id).copied())
            .unwrap_or_default();
        // The focused session's failure is on screen, so it is not unseen.
        if app.notify.focused()
            && let Some(active) = app.active
        {
            self.unseen.retain(|(session, _)| *session != active);
        }
        let state = State {
            session: app.active.map(derive::session_key).unwrap_or_default(),
            link: self.link,
            trust,
            mode: derive::mode(app),
            pending: pending.map(|(_, _, pending)| pending),
            failure: if self.unseen.is_empty() {
                Failure::Clear
            } else {
                Failure::Unseen
            },
            activity: if app
                .model
                .list
                .sessions
                .iter()
                .any(|row| row.status == SessionStatus::Running)
            {
                Activity::Working
            } else {
                Activity::Idle
            },
        };
        let shown = app.logo.director().state();
        let changed = [
            (Toggle::Trust, shown.trust != state.trust),
            (Toggle::Mode, shown.mode != state.mode),
        ];
        self.expected.retain(|(_, until)| *until > now);
        for (toggle, changed) in changed {
            if changed && self.expected.iter().any(|(e, _)| *e == toggle) {
                self.expected.retain(|(e, _)| *e != toggle);
                cues.push(Cue::ByUser(toggle));
            }
        }
        if self.stopping.is_some_and(|id| {
            app.model
                .row(id)
                .is_none_or(|row| row.status != SessionStatus::Running)
        }) {
            self.stopping = None;
            cues.push(Cue::Interrupted);
        }
        if self
            .dark
            .replace(app.appearance.dark())
            .is_some_and(|was| was != app.appearance.dark())
        {
            cues.push(Cue::ThemeSwitched);
        }
        if app.connection.local.busy == Some(Busy::Doing(LocalAction::Stop)) {
            cues.push(Cue::MasterStopped);
        }
        (state, cues)
    }

    fn failures(&mut self, app: &App) -> Option<Cue> {
        let failed: Vec<_> = derive::failures(app, self.since_millis).collect();
        self.unseen
            .retain(|key| failed.iter().any(|(failed, _)| failed == key));
        let mut cue = None;
        for (key, reason) in failed {
            if self.reported.insert(key) {
                self.unseen.insert(key);
                cue = Some(Cue::Failed(reason));
            }
        }
        cue
    }
}
