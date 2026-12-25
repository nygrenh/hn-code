//! Work that queues for its model holds nothing others need: turns, summaries and titles.
use crate::prelude::*;

use std::sync::{Arc, atomic::Ordering};

use serde_json::json;
use session::SummaryWriter;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::{Instant, timeout},
};
use turn_engine::TurnPhase;
use work_queue::{ItemState, StateKind, StopScope};

use super::{
    children::tool,
    choices::{SMALL, answer, question, small_budget, switch},
    fixtures::{
        Act, Exit, FakeProfile, Harness, SLOTS, WAIT, config, enqueue, exit_of, hanging_round,
        script_round, subscribe, text_round, wait_calls, wait_events,
    },
    stop::stop,
    summaries::{SUMMARY, long_round, starts, summarise},
    title::running_title_item,
    turn::timeout_shutdown,
    waits::occupy,
};
use crate::{DeltaMode, SessionHandle, Subscription, SubscriptionItem};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Work {
    Turn,
    Summary,
    /// A turn for which another model summarises first.
    TurnSummary,
    Title,
}

const EVERY_WORK: [Work; 4] = [Work::Turn, Work::Summary, Work::TurnSummary, Work::Title];

/// Work in the queue of its model, while the test holds every slot.
struct Queued {
    harness: Harness,
    handle: SessionHandle,
    exit: Exit,
    item: session::re_exports::ItemId,
    work: Work,
    /// Every `session-active` permit, which the queued work must have given back.
    others: OwnedSemaphorePermit,
    model: OwnedSemaphorePermit,
}

async fn every(slots: &Arc<Semaphore>) -> OwnedSemaphorePermit {
    let all = u32::try_from(SLOTS).expect("small");
    timeout(WAIT, Arc::clone(slots).acquire_many_owned(all))
        .await
        .expect("free in time")
        .expect("open")
}

async fn queued(work: Work) -> Queued {
    let (harness, handle, exit, item, model) = match work {
        Work::Title => {
            let (reply, title) = (text_round("reply"), text_round("A title"));
            let mut harness = Harness::untitled(vec![reply], vec![title], config(|_| {})).await;
            let model = every(&harness.resources.title_model).await;
            let (handle, exit, item) = running_title_item(&mut harness).await;
            (harness, handle, exit, item.id(), model)
        }
        Work::Turn | Work::Summary | Work::TurnSummary => {
            let rounds = vec![
                long_round("first"),
                long_round("second"),
                text_round(SUMMARY),
            ];
            let mut harness = Harness::new(rounds, config(|_| {})).await;
            let (handle, exit) = harness.start().await;
            for text in ["tidy up", "go on"] {
                let turn = enqueue(&handle, text).await;
                harness.wait_item(turn, ItemState::is_terminal).await;
            }
            if work == Work::TurnSummary {
                let small = FakeProfile::Model("small", small_budget());
                harness.models.set(SMALL, small);
                switch(&harness, &handle, SMALL).await;
            }
            let model = every(&harness.resources.model).await;
            let item = match work {
                Work::Summary => summarise(&handle, None).await,
                _ => enqueue(&handle, "more").await,
            };
            if work == Work::TurnSummary {
                let choice = question(&handle).await;
                answer(&handle, choice, SummaryWriter::Old).await;
                wait_events(&handle, |all| starts(all) == 1).await;
            }
            harness.wait_item(item, ItemState::is_executing).await;
            (harness, handle, exit, item, model)
        }
    };
    let others = occupy(&harness).await;
    Queued {
        harness,
        handle,
        exit,
        item,
        work,
        others,
        model,
    }
}

impl Queued {
    fn free_model_slots(&self) -> usize {
        let resources = &self.harness.resources;
        match self.work {
            Work::Title => resources.title_model.available_permits(),
            Work::Turn | Work::Summary | Work::TurnSummary => resources.model.available_permits(),
        }
    }

    /// Lets the work have a model slot; it then stands in line for `session-active`.
    async fn in_line(mut self) -> Self {
        drop(self.model.split(SLOTS));
        let deadline = Instant::now() + WAIT;
        while self.free_model_slots() != SLOTS - 1 {
            assert!(Instant::now() < deadline, "no slot taken: {:?}", self.work);
            tokio::task::yield_now().await;
        }
        self
    }

    async fn state(&self) -> StateKind {
        self.harness.item(self.item).await.state().kind()
    }
}

/// The work in the queue of its model, and in line for `session-active` after that.
async fn at_every_point(work: Work) -> [Queued; 2] {
    [queued(work).await, queued(work).await.in_line().await]
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_work_holds_no_permit_and_goes_on_with_both() {
    for work in EVERY_WORK {
        let queued = Box::pin(queued(work)).await.in_line().await;
        assert_eq!(queued.state().await, StateKind::Running, "{work:?}");
        let Queued {
            harness,
            item,
            others,
            ..
        } = queued;
        drop(others);
        let row = harness.wait_item(item, ItemState::is_terminal).await;
        assert_eq!(row.state(), &ItemState::Succeeded, "{work:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_ends_the_wait_at_once_at_every_point() {
    for work in EVERY_WORK {
        for queued in Box::pin(at_every_point(work)).await {
            let since = Instant::now();
            stop(&queued.handle, StopScope::Item(queued.item)).await;
            let ended = queued
                .harness
                .wait_item(queued.item, ItemState::is_terminal);
            assert_eq!(ended.await.state().kind(), StateKind::Stopped, "{work:?}");
            assert!(since.elapsed() < WAIT / 2);
            let Queued {
                harness,
                others,
                model,
                ..
            } = queued;
            drop((others, model));
            assert!(harness.resources.all_released(), "{work:?}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_and_a_crash_end_the_wait_at_once_at_every_point() {
    for (work, crash) in EVERY_WORK
        .into_iter()
        .flat_map(|it| [(it, false), (it, true)])
    {
        for queued in Box::pin(at_every_point(work)).await {
            let Queued {
                mut harness,
                handle,
                exit,
                item,
                others,
                model,
                ..
            } = queued;
            let since = Instant::now();
            if crash {
                harness.crash().await;
                drop((others, model));
                harness.resources.released().await;
            } else {
                timeout_shutdown(&handle).await;
                exit_of(exit).await.expect("clean exit");
                drop((others, model));
                assert!(harness.resources.all_released(), "{work:?}");
            }
            assert!(since.elapsed() < WAIT / 2);
            let (_handle, _exit) = harness.start().await;
            let state = harness.item(item).await.state().kind();
            assert_eq!(state, StateKind::Interrupted, "{work:?}, crash: {crash}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_during_a_request_gives_every_permit_back() {
    for work in EVERY_WORK {
        let Queued {
            mut harness,
            handle: _handle,
            others,
            model,
            ..
        } = Box::pin(queued(work)).await;
        let provider = match work {
            Work::Title => Arc::clone(&harness.models.title),
            Work::Turn | Work::Summary | Work::TurnSummary => Arc::clone(&harness.provider),
        };
        provider.clear();
        provider.push(hanging_round(&["half"]));
        let calls = provider.calls();
        drop((others, model));
        wait_calls(&provider, calls + 1).await;
        assert!(!harness.resources.all_released(), "{work:?}");
        harness.crash().await;
        harness.resources.released().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_master_that_closes_its_resources_ends_the_wait_at_every_point() {
    for work in EVERY_WORK {
        for queued in Box::pin(at_every_point(work)).await {
            let resources = &queued.harness.resources;
            for slots in [
                &resources.session_active,
                &resources.model,
                &resources.title_model,
            ] {
                slots.close();
            }
            let ended = queued
                .harness
                .wait_item(queued.item, ItemState::is_terminal);
            assert_eq!(ended.await.state().kind(), StateKind::Failed, "{work:?}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_free_model_costs_no_second_trip_through_the_line_for_session_active() {
    let rounds = vec![
        script_round("one", json!([["read", "{}"]])),
        script_round("two", json!([["read", "{}"]])),
        text_round("done"),
    ];
    let mut harness = Harness::new(rounds, config(|_| {})).await;
    harness.with_tools(vec![tool("read", agent::Effect::ReadWorkspace, Act::Reply)]);
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "look twice").await;
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
    assert_eq!(harness.provider.calls(), 3);
    assert_eq!(harness.resources.active_requests.load(Ordering::SeqCst), 1);
    let marks = harness.resources.marks.lock().expect("lock").join(" ");
    assert_eq!(marks, "sent answered sent answered sent answered");
}

/// Reads until the summary reports `wanted`.
async fn reports(live: &mut Subscription, wanted: TurnPhase) {
    let seen = async {
        loop {
            let item = live.next().await.expect("read").expect("open");
            if matches!(item, SubscriptionItem::SummaryProgress { phase, .. } if phase == wanted) {
                return;
            }
        }
    };
    timeout(WAIT, seen).await.expect("reported in time");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_summary_tells_every_client_what_it_waits_for() {
    for work in [Work::Summary, Work::TurnSummary] {
        Box::pin(told_about(work)).await;
    }
}

async fn told_about(work: Work) {
    let queued = Box::pin(queued(work)).await;
    let mut early = subscribe(&queued.handle, 0, None, DeltaMode::On).await;
    reports(&mut early, TurnPhase::QueuedForModel { ahead: 1 }).await;
    let queued = queued.in_line().await;
    let mut late = subscribe(&queued.handle, 0, None, DeltaMode::On).await;
    for live in [&mut early, &mut late] {
        reports(live, TurnPhase::WaitingForResource).await;
    }
    drop(queued.others);
    for live in [&mut early, &mut late] {
        reports(live, TurnPhase::WaitingForModel).await;
    }
}
