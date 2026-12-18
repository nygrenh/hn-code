//! What the adapter tells the logo happened.
use crate::prelude::*;

use std::time::{Duration, Instant};

use client_logo::{Answer, Cue, Failure, Toggle};
use client_state::re_exports::{ApprovalId, ProjectId, SessionId, Timestamp, TurnId};
use client_state::view::{
    ApprovalDecision, ApprovalState, AttentionEntry, AttentionState, FailureClass, Intent, Mode,
    Mutation, Q, ResolvedApprovalView,
};

use crate::app::FeedbackMsg;
use crate::app::feedback::Window;
use crate::app::{App, Message};
use crate::logo::Watch;
use crate::projects::{CatalogMsg, ModeChoice};

use super::{asking, demo};

/// Longer than the adapter waits for the user's own change to show.
const LATE: Duration = Duration::from_secs(60);

fn active(app: &App) -> Q<SessionId> {
    app.active.expect("demo opens a session")
}

fn other(app: &App) -> Q<SessionId> {
    app.model
        .list
        .sessions
        .iter()
        .map(|row| row.id)
        .find(|id| *id != active(app))
        .expect("demo has two sessions")
}

fn push(app: &mut App, session: Q<SessionId>, state: AttentionState) {
    std::sync::Arc::make_mut(&mut app.model)
        .attention
        .entries
        .push(AttentionEntry {
            session,
            project: ProjectId::from_bytes([1; 16]),
            seq: 9,
            // Later than any launch.
            at: Timestamp::from_unix_millis(4_000_000_000_000).expect("timestamp"),
            state,
            resolved: None,
        });
}

fn fail(app: &mut App, session: Q<SessionId>) {
    let state = AttentionState::TurnFailed {
        turn: TurnId::from_bytes([3; 16]),
        class: FailureClass::ProviderTimeout,
    };
    push(app, session, state);
}

fn focus(app: &mut App, focused: bool) {
    drop(app.update(Message::Feedback(FeedbackMsg::Focus(if focused {
        Window::Focused
    } else {
        Window::Away
    }))));
}

fn failed(cues: &[Cue]) -> bool {
    cues.iter().any(|cue| matches!(cue, Cue::Failed(_)))
}

fn answer(cues: &[Cue]) -> Option<Answer> {
    cues.iter().find_map(|cue| {
        if let Cue::Answered(answer) = cue {
            Some(*answer)
        } else {
            None
        }
    })
}

#[test]
fn a_failure_in_the_watched_session_leaves_no_status() {
    let mut app = demo();
    let mut watch = Watch::launched();
    let session = active(&app);
    fail(&mut app, session);
    let (state, cues) = watch.observe(&app, Instant::now());
    assert!(failed(&cues));
    assert_eq!(state.failure, Failure::Clear);
}

#[test]
fn a_failure_elsewhere_stays_until_that_session_is_shown() {
    let mut app = demo();
    let mut watch = Watch::launched();
    let elsewhere = other(&app);
    fail(&mut app, elsewhere);
    assert_eq!(
        watch.observe(&app, Instant::now()).0.failure,
        Failure::Unseen
    );
    app.active = Some(elsewhere);
    assert_eq!(
        watch.observe(&app, Instant::now()).0.failure,
        Failure::Clear
    );
}

#[test]
fn a_failure_behind_an_unfocused_window_clears_on_return() {
    let mut app = demo();
    let mut watch = Watch::launched();
    let session = active(&app);
    focus(&mut app, false);
    fail(&mut app, session);
    assert_eq!(
        watch.observe(&app, Instant::now()).0.failure,
        Failure::Unseen
    );
    focus(&mut app, true);
    assert_eq!(
        watch.observe(&app, Instant::now()).0.failure,
        Failure::Clear
    );
}

/// Answers the demo's question; `elsewhere` is how the master says it ended.
fn answered(own: Option<ApprovalDecision>, elsewhere: Option<ApprovalState>) -> Option<Answer> {
    let mut app = asking();
    let mut watch = Watch::launched();
    let now = Instant::now();
    watch.observe(&app, now);
    let approval = ApprovalId::from_bytes([5; 16]);
    if let Some(decision) = own {
        let mutation = Mutation::RespondApproval {
            session: active(&app),
            approval,
            decision,
            remember: None,
        };
        watch.intent(&Intent::Mutate(mutation), now);
    }
    let session = active(&app);
    std::sync::Arc::make_mut(&mut app.model)
        .attention
        .entries
        .clear();
    if let Some(state) = elsewhere {
        push(&mut app, session, AttentionState::None);
        if let Some(entry) = std::sync::Arc::make_mut(&mut app.model)
            .attention
            .entries
            .last_mut()
        {
            entry.resolved = Some(ResolvedApprovalView {
                approval,
                state,
                by: None,
            });
        }
    }
    answer(&watch.observe(&app, now).1)
}

#[test]
fn only_a_real_yes_or_no_is_echoed() {
    let yes = Some(ApprovalDecision::Approve);
    assert_eq!(answered(yes.clone(), None), Some(Answer::Yes));
    assert_eq!(
        answered(None, Some(ApprovalState::Denied)),
        Some(Answer::No)
    );
    // Another device got there first.
    assert_eq!(answered(yes, Some(ApprovalState::Denied)), Some(Answer::No));
    assert_eq!(answered(None, Some(ApprovalState::TimedOut)), None);
}

/// Whether a mode change seen `after` the user picked it counts as theirs.
fn own_mode_change(after: Duration) -> bool {
    let mut app = demo();
    let mut watch = Watch::launched();
    let now = Instant::now();
    watch.observe(&app, now);
    let session = active(&app);
    let pick = Message::Catalog(CatalogMsg::PickMode(session, ModeChoice::Mode(Mode::Plan)));
    watch.message(&pick, now);
    drop(app.update(pick));
    let cues = watch.observe(&app, now + after).1;
    cues.contains(&Cue::ByUser(Toggle::Mode))
}

#[test]
fn a_change_is_the_users_own_only_for_a_while() {
    assert!(own_mode_change(Duration::ZERO));
    assert!(!own_mode_change(LATE));
}

/// Whether moving to another session `after` a create reads as a new one.
fn new_session(create: bool, after: Duration) -> bool {
    let mut app = demo();
    let mut watch = Watch::launched();
    let now = Instant::now();
    watch.observe(&app, now);
    if create {
        let project = app.model.row(active(&app)).expect("listed").project;
        let mutation = Mutation::CreateSession {
            project: Q::new(active(&app).master(), project),
            title: None,
            policy: None,
        };
        watch.intent(&Intent::Mutate(mutation), now);
    }
    app.active = Some(other(&app));
    watch
        .observe(&app, now + after)
        .1
        .contains(&Cue::NewSession)
}

#[test]
fn only_a_create_makes_the_next_session_new() {
    assert!(new_session(true, Duration::ZERO));
    assert!(!new_session(false, Duration::ZERO));
    assert!(!new_session(true, LATE));
}

#[test]
fn the_logo_and_the_lane_agree_on_what_is_seen() {
    use crate::app::feedback::Place;

    let mut app = demo();
    let mut watch = Watch::launched();
    let session = active(&app);
    // With the conversation hidden the failure is not on screen.
    drop(app.update(Message::TogglePane(crate::dock::Pane::Queue)));
    drop(app.update(Message::TogglePane(crate::dock::Pane::Conversation)));
    assert!(!app.viewer().sees(Place::Conversation(session)));
    fail(&mut app, session);
    assert_eq!(
        watch.observe(&app, Instant::now()).0.failure,
        Failure::Unseen
    );
    drop(app.update(Message::TogglePane(crate::dock::Pane::Conversation)));
    assert!(app.viewer().sees(Place::Conversation(session)));
    assert_eq!(
        watch.observe(&app, Instant::now()).0.failure,
        Failure::Clear
    );
}
