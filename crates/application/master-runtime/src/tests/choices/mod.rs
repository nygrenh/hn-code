//! Questions across the runtime: the session list, prices, a restart and an edited profile.
use crate::prelude::*;

use std::sync::Arc;

use agent::{ModelCatalog, ModelCatalogSource, ModelDescriptor, ModelPricing};
use base::BoxFuture;
use catalog::{ContextWindow, ContextWindowTokens, ModelName, ProfileParams, ProviderKind};
use id_base::{ItemId, ProfileId, SessionId, SummaryChoiceId};
use runtime_base::CancellationToken;
use session::{ChoiceEnd, ModelChoice, SummaryWriter, WithdrawnReason};
use session_runtime::{
    ChoiceState, EnqueueRequest, ModelResolver, ModelUnusable, NamedModel,
    RespondSummaryChoiceRequest, WriterOutlook,
};
use tokio::time::timeout;
use work_queue::{
    Delivery, EnqueueCommand, ItemPayload, ItemState, Lane, ProfileChoice, SetPolicy,
    TimeoutChoice, TurnOverrides, TurnPayload,
};

use super::{
    catalogue::descriptor,
    fixtures::{
        Env, Step, WAIT, add_profile, config, create_command, device, enqueue, key,
        profile_command, register, shutdown, text_round, wait_for,
    },
};
use crate::{AddProfile, AttentionKind, MasterRuntime, SummaryCost, UpdateProfile, WriterReadouts};

/// Lists the model of every test profile at one picodollar in and two out.
#[derive(Debug)]
struct Prices;

fn listed(id: &str) -> ModelDescriptor {
    let price = |pico| catalog::re_exports::PicoUsd::from_pico(pico).into();
    let listed = descriptor(id, true);
    ModelDescriptor {
        pricing: ModelPricing {
            prompt: price(1),
            completion: price(2),
            ..listed.pricing
        },
        ..listed
    }
}

impl ModelCatalogSource for Prices {
    fn fetch(
        &self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<ModelCatalog, agent::Error>> {
        Box::pin(async { ModelCatalog::try_new(vec![listed("fake-model")], 0) })
    }
}

fn window(tokens: u32) -> ProfileParams {
    ProfileParams {
        context_window: Some(ContextWindow {
            tokens: ContextWindowTokens::try_from(tokens).expect("tokens"),
            source: catalog::WindowSource::User,
        }),
        ..ProfileParams::default()
    }
}

async fn queue(runtime: &MasterRuntime, session_id: SessionId, turn: TurnPayload) -> ItemId {
    let command = EnqueueCommand::new(
        Lane::Turn,
        ItemPayload::Turn(turn),
        TurnOverrides::default(),
        Delivery::NextTurn,
    );
    let request = EnqueueRequest {
        command: command.expect("command"),
        by: person(),
        key: key(),
        uploads: Vec::new(),
    };
    let queued = timeout(WAIT, runtime.enqueue(session_id, request)).await;
    queued.expect("in time").expect("queued").item.id()
}

async fn done(env: &Env, session_id: SessionId, item: ItemId) -> ItemState {
    wait_for("the end of an item", || async {
        let state = env.item(session_id, item).await.state().clone();
        state.is_terminal().then_some(state)
    })
    .await
}

/// The question the session list shows, with both model names.
async fn waiting(
    runtime: &MasterRuntime,
    session_id: SessionId,
) -> Option<(SummaryChoiceId, String, String)> {
    let limit = catalog::PageLimit::try_from(8).expect("limit");
    let page = runtime
        .list_attention(None, limit)
        .await
        .expect("attention");
    page.items.into_iter().find_map(|item| match item.kind {
        AttentionKind::AwaitingChoice {
            choice_id,
            old_model,
            new_model,
        } if item.session_id == session_id => Some((choice_id, old_model, new_model)),
        _ => None,
    })
}

async fn asked(runtime: &MasterRuntime, session_id: SessionId) -> SummaryChoiceId {
    let (choice, old, new) = wait_for("a question", || waiting(runtime, session_id)).await;
    assert_eq!((old.as_str(), new.as_str()), ("fake-model", "small-model"));
    choice
}

const SUMMARY: &str = "## Goal\nTidy.\n## What the user asked for\nTidying.\n## Decisions\nNone\n\
## State of the work\nHalf done.\n## Files\na.rs\n## Open steps\nThe rest.\n## Useful results\nNone";

/// A summary as text, from a model that counted a long request.
fn long_answer() -> Vec<Step> {
    let mut round = text_round(SUMMARY);
    round.insert(
        2,
        Step::Event(agent::ModelEvent::Usage(agent::TokenUsage {
            input: 9_000,
            output: 5,
            ..agent::TokenUsage::default()
        })),
    );
    round.remove(3);
    round
}

struct Asked {
    session: SessionId,
    small: ProfileId,
    item: ItemId,
    choice: SummaryChoiceId,
}

/// A conversation that does not fit the model it was switched to, and `/summarise`.
async fn ask(runtime: &MasterRuntime, env: &Env) -> Asked {
    let project = register(runtime, env).await;
    let large = add_profile(runtime, "large", None).await;
    let small = AddProfile {
        model: ModelName::try_from("small-model").expect("model"),
        params: window(4_000),
        ..profile_command("small", None)
    };
    let small = runtime.add_profile(small, device(), key()).await;
    let small = small.expect("added").value.parts().profile_id;
    let mut command = create_command(&project, Some(large.parts().profile_id));
    command.title = Some(work_queue::Title::new("choices").expect("title"));
    let created = runtime.create_session(command, device(), key()).await;
    let session = created.expect("created").value.parts().session_id;
    for _ in 0..3 {
        let item = enqueue(runtime, session, &"words to read ".repeat(600)).await;
        assert_eq!(done(env, session, item).await, ItemState::Succeeded);
    }
    let change = SetPolicy::new(
        None,
        ProfileChoice::Set(small),
        TimeoutChoice::Keep,
        Vec::new(),
    );
    let change = TurnPayload::SetPolicy(change.expect("a change"));
    let change = queue(runtime, session, change).await;
    assert_eq!(done(env, session, change).await, ItemState::Succeeded);
    let item = queue(runtime, session, TurnPayload::Summarise { focus: None }).await;
    let choice = asked(runtime, session).await;
    Asked {
        session,
        small,
        item,
        choice,
    }
}

fn answer(choice: SummaryChoiceId, writer: SummaryWriter) -> RespondSummaryChoiceRequest {
    RespondSummaryChoiceRequest {
        choice,
        writer,
        by: person(),
        key: key(),
    }
}

async fn cleared(runtime: &MasterRuntime, session_id: SessionId) {
    wait_for("the question to go", || async {
        waiting(runtime, session_id).await.is_none().then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_is_listed_through_a_restart_until_it_is_answered() {
    let mut env = Env::new(vec![long_answer()]);
    let prices = Arc::new(Prices) as Arc<dyn ModelCatalogSource>;
    env.catalogs
        .register(ProviderKind::OpenAi, prices)
        .expect("registered");
    let runtime = env.start().await;
    let open = ask(&runtime, &env).await;
    shutdown(runtime).await;

    let runtime = env.try_start(config(|_| {})).await.expect("restart");
    assert_eq!(asked(&runtime, open.session).await, open.choice);
    let read = runtime.read_summary_choice(open.session, open.choice).await;
    let read = read.expect("a view");
    assert_eq!(read.record.item_id, open.item);
    let writers = both(read.state);
    let WriterOutlook::Ready { forecast, .. } = &writers.old.outlook else {
        panic!("usable: {:?}", writers.old);
    };
    let cost = forecast.input_tokens + 2 * forecast.output_tokens;
    let SummaryCost::UpTo(most) = writers.old.cost else {
        panic!("a price: {:?}", writers.old);
    };
    assert_eq!(most.as_pico(), cost);
    assert!(matches!(writers.new.outlook, WriterOutlook::Ready { .. }));
    assert_eq!(writers.new.cost, SummaryCost::Unknown, "not listed");

    let old = answer(open.choice, SummaryWriter::Old);
    let answered = runtime.respond_summary_choice(open.session, old).await;
    assert_eq!(answered.expect("answered").writer, SummaryWriter::Old);
    assert_eq!(
        done(&env, open.session, open.item).await,
        ItemState::Succeeded
    );
    cleared(&runtime, open.session).await;
    let late = answer(open.choice, SummaryWriter::New);
    let late = runtime.respond_summary_choice(open.session, late).await;
    assert!(matches!(
        late.expect_err("too late").kind(),
        ErrorKind::Session {
            kind: session_runtime::ErrorKind::SummaryChoiceClosed { .. }
        }
    ));
    let read = runtime.read_summary_choice(open.session, open.choice).await;
    let state = read.expect("a view").state;
    assert!(matches!(state, ChoiceState::Closed(_)));
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edited_profile_reaches_the_waiting_session() {
    let env = Env::new(vec![long_answer()]);
    let runtime = env.start().await;
    let open = ask(&runtime, &env).await;
    let update = UpdateProfile {
        params: Some(window(12_000)),
        ..edit(&runtime, open.small).await
    };
    let updated = runtime.update_profile(update, device(), key()).await;
    updated.expect("updated");
    assert_eq!(
        done(&env, open.session, open.item).await,
        ItemState::Succeeded
    );
    cleared(&runtime, open.session).await;
    let read = runtime.read_summary_choice(open.session, open.choice).await;
    let end = read.expect("a view").record.resolution.map(|end| end.end);
    let fits = ChoiceEnd::Withdrawn(WithdrawnReason::FitsNow);
    assert_eq!(end, Some(fits));
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_previous_model_that_cannot_be_used_is_named_with_its_reason() {
    let env = Env::new(vec![long_answer()]);
    let runtime = env.start().await;
    let open = ask(&runtime, &env).await;
    let read = runtime.read_summary_choice(open.session, open.choice).await;
    let old = read.expect("a view").record.question.old;
    let renamed = UpdateProfile {
        model: Some(ModelName::try_from("renamed").expect("model")),
        ..edit(&runtime, old.profile_id).await
    };
    let updated = runtime.update_profile(renamed, device(), key()).await;
    updated.expect("updated");
    let read = runtime.read_summary_choice(open.session, open.choice).await;
    let writers = both(read.expect("a view").state);
    let model = session::re_exports::BoundedText::new("renamed").expect("fits");
    assert_eq!(
        writers.old.outlook,
        WriterOutlook::Unusable(ModelUnusable::OtherModel { model })
    );
    assert_eq!(asked(&runtime, open.session).await, open.choice);

    let gone = ModelChoice {
        profile_id: ProfileId::from_bytes([77; 16]),
        ..old.clone()
    };
    let without_key = AddProfile {
        provider: catalog::OpenRouterSettings::default().into(),
        ..profile_command("keyless", None)
    };
    let without_key = runtime.add_profile(without_key, device(), key()).await;
    let without_key = ModelChoice {
        profile_id: without_key.expect("added").value.parts().profile_id,
        ..old
    };
    for (model, reason) in [
        (gone, ModelUnusable::ProfileRemoved),
        (without_key, ModelUnusable::SecretMissing),
    ] {
        let named = runtime.models().resolve_named(&model).await;
        let NamedModel::Unusable(found) = named.expect("resolved") else {
            panic!("unusable, because {reason:?}");
        };
        assert_eq!(found, reason);
    }
    shutdown(runtime).await;
}

/// An update of a profile that changes nothing yet.
async fn edit(runtime: &MasterRuntime, profile_id: ProfileId) -> UpdateProfile {
    let limit = catalog::PageLimit::try_from(8).expect("limit");
    let listed = runtime.list_profiles(limit).await.expect("profiles");
    let mut parts = listed.iter().map(|listed| listed.profile.parts());
    let parts = parts.find(|parts| parts.profile_id == profile_id);
    UpdateProfile {
        profile_id,
        expected_revision: parts.expect("listed").revision,
        name: None,
        model: None,
        base_url: None,
        params: None,
        provider: None,
    }
}

const fn person() -> work_queue::Actor {
    work_queue::Actor::Device(id_base::DeviceId::from_bytes([3; 32]))
}

/// What both answers of an open question mean.
#[track_caller]
fn both(state: ChoiceState<WriterReadouts>) -> WriterReadouts {
    match state {
        ChoiceState::Open(writers) => writers,
        ChoiceState::Closed(end) => panic!("closed: {end:?}"),
    }
}
