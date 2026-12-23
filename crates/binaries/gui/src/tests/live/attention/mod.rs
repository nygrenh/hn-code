//! Activity answers are addressed to the displayed approval on its owning master.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{ApprovalId, MasterId, ProjectId, SessionId, Timestamp};
use client_state::view::{
    ActionOutcome, ApprovalDecision, ApprovalState, AttentionEntry, AttentionState, Intent,
    IntentFailure, IntentId, Mutation, MutationKind, PendingState, PendingView, Q,
    ResolvedApprovalView,
};
use iced::advanced::widget::{Id, Operation, operation::Focusable};
use iced::{Element, Event, Font, Pixels, Rectangle, Size, mouse};
use iced_runtime::user_interface::{Cache, UserInterface};

use crate::app::Message;
use crate::approvals::{ActivityAnswer, ApprovalMsg, Key};

use super::connected;
mod ending;

pub(super) fn renderer() -> iced::Renderer {
    iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(Font::DEFAULT, Pixels(14.0)))
}

pub(super) fn input(
    ui: &mut UserInterface<'_, Message, iced::Theme, iced::Renderer>,
    renderer: &mut iced::Renderer,
    event: Event,
    cursor: mouse::Cursor,
) -> Vec<Message> {
    let mut messages = Vec::new();
    let _ = ui.update(
        &[event],
        cursor,
        renderer,
        &mut iced::advanced::clipboard::Null,
        &mut messages,
    );
    messages
}

#[derive(Default)]
pub(super) struct Inspect {
    pub(super) controls: Vec<(Option<Id>, Rectangle)>,
    pub(super) text: Vec<String>,
    pub(super) scrolls: Vec<Id>,
}

impl Operation for Inspect {
    fn traverse(&mut self, widgets: &mut dyn FnMut(&mut dyn Operation)) {
        widgets(self);
    }

    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, _: &mut dyn Focusable) {
        self.controls.push((id.cloned(), bounds));
    }

    fn text(&mut self, _: Option<&Id>, _: Rectangle, text: &str) {
        self.text.push(text.to_owned());
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        _: Rectangle,
        _: iced::Vector,
        _: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        self.scrolls.extend(id.cloned());
    }
}

fn approval(master: u8) -> (Key, AttentionEntry) {
    let session = Q::new(
        MasterId::from_bytes([master; 32]),
        SessionId::from_bytes([8; 16]),
    );
    let approval = ApprovalId::from_bytes([9; 16]);
    let entry = AttentionEntry {
        session,
        project: ProjectId::from_bytes([2; 16]),
        seq: 1,
        at: Timestamp::UNIX_EPOCH,
        state: AttentionState::AwaitingApproval {
            approval,
            tool: "read_file".into(),
            args_preview: r#"{"path":"notes.md"}"#.into(),
            count: 1,
        },
        resolved: None,
    };
    ((session, approval), entry)
}

fn view(app: &crate::app::App) -> Element<'_, Message> {
    crate::approvals::list(app, app.view_ctx())
}

const SIZE: Size = Size::new(700.0, 360.0);

fn cursor(
    ui: &mut UserInterface<'_, Message, iced::Theme, iced::Renderer>,
    renderer: &iced::Renderer,
    (session, approval): Key,
    label: &str,
) -> mouse::Cursor {
    let id = Id::from(format!(
        "attention-{label}:{}:{}:{approval}",
        session.master(),
        session.id()
    ));
    let mut inspect = Inspect::default();
    ui.operate(renderer, &mut inspect);
    let bounds = inspect
        .controls
        .iter()
        .find_map(|(control, bounds)| (control.as_ref() == Some(&id)).then_some(bounds))
        .expect("answer control is visible");
    mouse::Cursor::Available(bounds.center())
}

fn press() -> Event {
    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
}

fn release() -> Event {
    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
}

#[test]
fn activity_answers_an_unopened_session_on_another_master() {
    let (mut app, recorder) = connected();
    let (key, entry) = approval(71);
    let selected = app.active;
    assert_ne!(selected, Some(key.0));
    assert!(app.model.transcript(key.0).is_none());
    Arc::make_mut(&mut app.model).attention.entries = vec![entry];

    for (label, decision) in [
        ("Approve", ApprovalDecision::Approve),
        (
            "Deny",
            ApprovalDecision::Deny {
                reason: String::new(),
            },
        ),
    ] {
        let mut renderer = renderer();
        let mut ui = UserInterface::build(view(&app), SIZE, Cache::default(), &mut renderer);
        let cursor = cursor(&mut ui, &renderer, key, label);
        assert!(input(&mut ui, &mut renderer, press(), cursor).is_empty());
        let messages = input(&mut ui, &mut renderer, release(), cursor);
        assert_eq!(messages.len(), 1);
        drop(ui);
        for message in messages {
            drop(app.update(message));
        }
        assert_eq!(
            recorder.take(),
            [Intent::Mutate(Mutation::RespondApproval {
                session: key.0,
                approval: key.1,
                decision,
                remember: None,
            })]
        );
        assert_eq!(app.active, selected);
    }

    let target = crate::approvals::target(key);
    Arc::make_mut(&mut app.model).test_pending.insert(
        target,
        PendingView {
            intent: IntentId::new(9),
            kind: MutationKind::RespondApproval,
            state: PendingState::Queued,
        },
    );
    drop(app.update(Message::Approval(ApprovalMsg::Activity(
        key,
        ActivityAnswer::Approve,
    ))));
    assert!(recorder.take().is_empty());

    let model = Arc::make_mut(&mut app.model);
    model.test_pending.remove(&target);
    model.test_outcomes.insert(
        target,
        ActionOutcome {
            intent: IntentId::new(9),
            kind: MutationKind::RespondApproval,
            result: Err(IntentFailure::ApprovalResolved {
                state: ApprovalState::Denied,
                by: None,
            }),
        },
    );
    let entry = model
        .attention
        .entries
        .first_mut()
        .expect("pending approval");
    entry.state = AttentionState::None;
    entry.resolved = Some(ResolvedApprovalView {
        approval: key.1,
        state: ApprovalState::Denied,
        by: None,
    });
    drop(app.update(Message::Approval(ApprovalMsg::Activity(
        key,
        ActivityAnswer::Approve,
    ))));
    assert!(recorder.take().is_empty());

    let mut renderer = renderer();
    let mut ui = UserInterface::build(view(&app), SIZE, Cache::default(), &mut renderer);
    let mut inspect = Inspect::default();
    ui.operate(&renderer, &mut inspect);
    assert!(
        inspect
            .text
            .iter()
            .any(|text| text.contains("answered elsewhere first"))
    );
}

#[test]
fn an_activity_press_cannot_move_to_the_row_that_replaces_it() {
    let (mut app, recorder) = connected();
    let (key, a) = approval(71);
    let (_, b) = approval(72);
    Arc::make_mut(&mut app.model).attention.entries = vec![a, b];
    let mut renderer = renderer();
    let mut ui = UserInterface::build(view(&app), SIZE, Cache::default(), &mut renderer);
    let cursor = cursor(&mut ui, &renderer, key, "Approve");
    assert!(input(&mut ui, &mut renderer, press(), cursor).is_empty());
    let cache = ui.into_cache();
    Arc::make_mut(&mut app.model).attention.entries.swap(0, 1);
    let mut ui = UserInterface::build(view(&app), SIZE, cache, &mut renderer);
    assert!(input(&mut ui, &mut renderer, release(), cursor).is_empty());
    drop(ui);

    Arc::make_mut(&mut app.model)
        .attention
        .entries
        .retain(|entry| entry.session != key.0);
    drop(app.update(Message::Approval(ApprovalMsg::Activity(
        key,
        ActivityAnswer::Approve,
    ))));
    assert!(recorder.take().is_empty());
}
