//! Plans across the runtime: the session list, answers, a restart, and the measured context.
use crate::prelude::*;

use id_base::{PlanId, SessionId, TurnId};
use session_runtime::{
    RespondPlanRequest,
    re_exports::{PlanAnswer, PlanChoice, PlanDecision, PlanStart},
};
use tokio::time::timeout;
use work_queue::{Mode, Title};

use super::fixtures::{
    Env, WAIT, add_profile, config, create_command, device, enqueue, key, register, script_round,
    shutdown, text_round, wait_for,
};
use crate::{AttentionKind, MasterRuntime};

async fn attention(runtime: &MasterRuntime, session_id: SessionId) -> Option<AttentionKind> {
    let page = runtime
        .list_attention(None, catalog::PageLimit::try_from(8).expect("limit"))
        .await
        .expect("attention");
    let mut items = page.items.into_iter();
    items
        .find(|item| item.session_id == session_id)
        .map(|item| item.kind)
}

async fn ready(runtime: &MasterRuntime, session_id: SessionId) -> (PlanId, TurnId, String) {
    wait_for("a ready plan", || async {
        match attention(runtime, session_id).await {
            Some(AttentionKind::PlanReady {
                plan_id,
                turn_id: Some(turn_id),
                title,
            }) => Some((plan_id, turn_id, title)),
            _ => None,
        }
    })
    .await
}

fn answer(plan: PlanId, expected_leaf: TurnId, choice: PlanChoice) -> RespondPlanRequest {
    RespondPlanRequest {
        answer: PlanAnswer {
            plan,
            expected_leaf,
            choice,
        },
        by: work_queue::Actor::Master,
        key: key(),
    }
}

/// A session in "Plan first" with a title, so no title job runs.
async fn planning(runtime: &MasterRuntime, env: &Env) -> SessionId {
    let project = register(runtime, env).await;
    let profile = add_profile(runtime, "one", None).await;
    let mut command = create_command(&project, Some(profile.parts().profile_id));
    command.mode = Some(Mode::Plan);
    command.title = Some(Title::new("plans").expect("title"));
    let created = timeout(WAIT, runtime.create_session(command, device(), key())).await;
    let created = created.expect("create in time").expect("create session");
    created.value.parts().session_id
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ready_plan_is_listed_through_a_restart_until_it_is_accepted() {
    let env = Env::new(vec![
        script_round("call-1", &["plan:Add retry"]),
        text_round("here is the plan"),
        text_round("done"),
    ]);
    let runtime = env.start().await;
    let session_id = planning(&runtime, &env).await;
    enqueue(&runtime, session_id, "plan it").await;
    let (plan, leaf, title) = ready(&runtime, session_id).await;
    assert_eq!(title, "Add retry");
    shutdown(runtime).await;

    let runtime = env.try_start(config(|_| {})).await.expect("restart");
    assert_eq!(ready(&runtime, session_id).await, (plan, leaf, title));
    let accept = PlanChoice::Accept {
        start: PlanStart::Fresh,
        note: None,
    };
    let request = answer(plan, leaf, accept);
    let answered = runtime.respond_plan(session_id, request.clone()).await;
    let answered = answered.expect("accepted");
    assert!(matches!(answered.decision, PlanDecision::Accepted { .. }));
    wait_for("the work to be done", || async {
        let kind = attention(&runtime, session_id).await;
        matches!(kind, Some(AttentionKind::TurnFinished { .. })).then_some(())
    })
    .await;
    let again = runtime.respond_plan(session_id, request).await;
    assert!(again.expect("replayed").replayed);

    let late = runtime
        .respond_plan(session_id, answer(plan, leaf, PlanChoice::Reject))
        .await
        .expect_err("already decided");
    assert!(matches!(
        late.kind(),
        ErrorKind::Session {
            kind: session_runtime::ErrorKind::PlanRefused { .. }
        }
    ));
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejected_plan_leaves_the_list() {
    let env = Env::new(vec![
        script_round("call-1", &["plan:Add retry"]),
        text_round("here is the plan"),
    ]);
    let runtime = env.start().await;
    let session_id = planning(&runtime, &env).await;
    enqueue(&runtime, session_id, "plan it").await;
    let (plan, leaf, _) = ready(&runtime, session_id).await;
    let rejected = runtime
        .respond_plan(session_id, answer(plan, leaf, PlanChoice::Reject))
        .await;
    assert_eq!(rejected.expect("rejected").decision, PlanDecision::Rejected);
    wait_for("an empty list", || async {
        attention(&runtime, session_id)
            .await
            .is_none()
            .then_some(())
    })
    .await;
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_one_time_read_measures_an_open_and_a_closed_session_alike() {
    let env = Env::new(vec![text_round("hello")]);
    let runtime = env.start().await;
    let session_id = planning(&runtime, &env).await;
    let item = enqueue(&runtime, session_id, "hi").await;
    let _done = wait_for("the turn", || async {
        env.item(session_id, item)
            .await
            .state()
            .is_terminal()
            .then_some(())
    })
    .await;
    let open = runtime.session_readout(session_id).await.expect("readout");
    let open_context = open.context.expect("measured");
    assert_eq!(open_context.leaf, open.active_leaf);
    shutdown(runtime).await;

    let runtime = env.try_start(config(|_| {})).await.expect("restart");
    assert_eq!(runtime.open_actors().await.expect("actors"), 0);
    let closed = runtime.session_readout(session_id).await.expect("readout");
    let closed_context = closed.context.expect("measured");
    assert_eq!(closed_context.usage, open_context.usage);
    assert_eq!(closed_context.leaf, open_context.leaf);
    assert_eq!(runtime.open_actors().await.expect("actors"), 0);
    shutdown(runtime).await;
}
