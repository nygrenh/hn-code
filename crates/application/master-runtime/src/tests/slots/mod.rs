//! `session-active` and the queues of the model servers together: neither blocks the other.
use crate::prelude::*;

use std::sync::{Arc, atomic::Ordering};

use catalog::{ModelServerSettings, QueueOrder, SetModelServer};
use id_base::{ProfileId, ServerAddress, SessionId};
use session_runtime::{
    DeltaMode, EventCursor, SubscribeRequest, SubscriptionItem, re_exports::TurnPhase,
};
use tokio::{sync::Semaphore, time::timeout};

use super::{
    approvals::{idle_after_turn, titled},
    fixtures::{
        Env, ProcessTool, Step, WAIT, config, device, enqueue, held_text_round, key,
        profile_command, register, shutdown, text_round, tool_round, wait_for,
    },
};
use crate::MasterRuntime;

/// Sessions of one runtime where `ACTIVE` may work at once.
struct Sessions {
    runtime: MasterRuntime,
    project: catalog::Project,
    /// A model server that takes one request at a time.
    busy: ProfileId,
    /// A server of its own.
    other: ProfileId,
}

const ACTIVE: usize = 2;

impl Sessions {
    async fn start(env: &Env, order: QueueOrder) -> Self {
        let limits = config(|parts| parts.max_executing_sessions = ACTIVE);
        let runtime = env.try_start(limits).await.expect("start runtime");
        let project = register(&runtime, env).await;
        let busy = add_server(&runtime, "busy", "http://localhost:1", order).await;
        let other = add_server(&runtime, "other", "http://localhost:2", order).await;
        Self {
            runtime,
            project,
            busy,
            other,
        }
    }

    /// Starts a turn in a new session.
    async fn ask(&self, profile: ProfileId, title: &str) -> SessionId {
        let session = titled(&self.runtime, &self.project, Some(profile), title).await;
        enqueue(&self.runtime, session, "go").await;
        session
    }

    /// Waits until the running turn of `session` reports `wanted`.
    async fn reports(&self, session: SessionId, wanted: impl Fn(TurnPhase) -> bool) {
        let from = EventCursor {
            after_seq: 0,
            after_hash: None,
        };
        let deltas = DeltaMode::On;
        let request = SubscribeRequest { from, deltas };
        let live = self.runtime.subscribe(session, request).await;
        let mut live = live.expect("subscribed");
        let seen = async {
            loop {
                let item = live.next().await.expect("read").expect("open");
                if matches!(item, SubscriptionItem::Progress { phase, .. } if wanted(phase)) {
                    return;
                }
            }
        };
        timeout(WAIT, seen).await.expect("reported in time");
    }

    async fn queued(&self, session: SessionId) {
        let queued = |phase| matches!(phase, TurnPhase::QueuedForModel { .. });
        self.reports(session, queued).await;
    }

    async fn phase(&self, session: SessionId, wanted: TurnPhase) {
        self.reports(session, |phase| phase == wanted).await;
    }
}

async fn add_server(
    runtime: &MasterRuntime,
    name: &str,
    url: &str,
    order: QueueOrder,
) -> ProfileId {
    let mut command = profile_command(name, None);
    command.base_url = Some(url.try_into().expect("url"));
    let added = runtime.add_profile(command, device(), key()).await;
    let address = ServerAddress::of_url(url).expect("address");
    let settings = ModelServerSettings {
        requests_at_once: Some(1_u16.try_into().expect("one")),
        order,
        ..ModelServerSettings::for_address(&address)
    };
    let set = runtime.set_model_server(SetModelServer { address, settings });
    set.await.expect("one at a time");
    added.expect("profile").value.parts().profile_id
}

#[tokio::test(flavor = "multi_thread")]
async fn more_sessions_queue_at_one_server_than_may_work_while_another_server_answers() {
    let release = Arc::new(Semaphore::new(0));
    let env = Env::new(vec![held_text_round("one", &release), text_round("done")]);
    let sessions = Sessions::start(&env, QueueOrder::ToEnd).await;
    let first = sessions.ask(sessions.busy, "first").await;
    sessions.phase(first, TurnPhase::Streaming).await;
    let mut waiting = vec![first];
    for title in ["two", "three", "four", "five"] {
        let session = sessions.ask(sessions.busy, title).await;
        sessions.queued(session).await;
        waiting.push(session);
    }
    assert!(waiting.len() > ACTIVE);
    let elsewhere = sessions.ask(sessions.other, "elsewhere").await;
    idle_after_turn(&sessions.runtime, elsewhere).await;

    release.add_permits(1);
    for session in waiting {
        idle_after_turn(&sessions.runtime, session).await;
    }
    shutdown(sessions.runtime).await;
}

/// One session has the only model slot and needs `session-active`; another has
/// `session-active` and needs the model. No permit is free besides.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_with_the_model_and_one_with_session_active_do_not_block_each_other() {
    let [round, tool, elsewhere] = std::array::from_fn(|_| Arc::new(Semaphore::new(0)));
    let mut first = tool_round("c1");
    first.insert(0, Step::Hold(Arc::clone(&round)));
    let rounds = vec![
        first,
        held_text_round("elsewhere", &elsewhere),
        text_round("done"),
    ];
    let command = Arc::new(ProcessTool::gated(&tool));
    let env = Env::new(rounds).with_tool(Arc::clone(&command) as Arc<dyn agent::Tool>);
    let sessions = Sessions::start(&env, QueueOrder::TakeTurns).await;
    let works = sessions.ask(sessions.busy, "works").await;
    sessions.phase(works, TurnPhase::WaitingForModel).await;
    let waits = sessions.ask(sessions.busy, "waits").await;
    sessions.queued(waits).await;
    // It takes the permit that the queued one gave back.
    let other = sessions.ask(sessions.other, "other").await;
    sessions.phase(other, TurnPhase::Streaming).await;

    round.add_permits(1);
    // It has the model slot now, and every `session-active` permit is in use.
    sessions.phase(waits, TurnPhase::WaitingForResource).await;
    wait_for("the running tool", || async {
        (command.invoked.load(Ordering::SeqCst) == 1).then_some(())
    })
    .await;
    tool.add_permits(1);
    // The other server still holds its permit, so these two settle it among themselves.
    idle_after_turn(&sessions.runtime, waits).await;
    idle_after_turn(&sessions.runtime, works).await;
    elsewhere.add_permits(1);
    idle_after_turn(&sessions.runtime, other).await;
    shutdown(sessions.runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn many_sessions_with_tools_all_finish_in_either_order() {
    for order in [QueueOrder::ToEnd, QueueOrder::TakeTurns] {
        let titles = ["one", "two", "three", "four", "five", "six"];
        // Whoever asks gets the next round: some turns use two tools, some none.
        let rounds = titles.into_iter().map(tool_round);
        let env = Env::new(rounds.chain([text_round("done")]).collect())
            .with_tool(Arc::new(ProcessTool::new()));
        let sessions = Sessions::start(&env, order).await;
        let mut asked = Vec::new();
        for title in titles {
            asked.push(sessions.ask(sessions.busy, title).await);
        }
        for session in asked {
            idle_after_turn(&sessions.runtime, session).await;
        }
        shutdown(sessions.runtime).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_with_a_full_queue_ends_at_once() {
    let release = Arc::new(Semaphore::new(0));
    let env = Env::new(vec![held_text_round("one", &release)]);
    let sessions = Sessions::start(&env, QueueOrder::ToEnd).await;
    let first = sessions.ask(sessions.busy, "first").await;
    sessions.phase(first, TurnPhase::Streaming).await;
    for title in ["two", "three", "four"] {
        let session = sessions.ask(sessions.busy, title).await;
        sessions.queued(session).await;
    }
    shutdown(sessions.runtime).await;
}
