//! Catalogue reads and profile edits travel to the master and back.

use hn_code_client_runtime::re_exports::view::{
    BaseUrlChange, CatalogRefresh, ClientEvent, Intent, IntentId, IntentReply, IntentStatus,
    ModelParam, ModelsQuery, Mutation, OpenRouterView, PriceView, ProviderKind, ProviderView,
    ReadRequest, SortBy,
};
use hn_code_client_runtime::{EventStream, RuntimeEvent};
use protocol::{ClientBody, ModelParamCode, ProviderKindCode, RefreshCatalog, SortByCode};

use crate::common::{Fixture, bounded, config, deadline, wait_event, wait_ready};
use crate::fake::{FakeMaster, Options, Seen};
use crate::fake_profiles::{MODELS, PROFILE};

async fn finished(events: &mut EventStream, id: IntentId) -> IntentStatus {
    wait_event(events, |event| match event {
        RuntimeEvent::Client(ClientEvent::Intent { id: found, status })
            if found == id && !matches!(status, IntentStatus::Queued) =>
        {
            Some(status)
        }
        _ => None,
    })
    .await
}

fn query(after: Option<hn_code_client_runtime::re_exports::view::PageCursor>) -> ModelsQuery {
    ModelsQuery {
        provider: ProviderKind::OpenRouter,
        text: Some(String::from("gpt")),
        require: vec![ModelParam::Tools],
        refresh: CatalogRefresh::Refresh,
        after,
        limit: 1,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_models_pages_through_the_master_catalogue() {
    bounded(async {
        let mut fake = FakeMaster::start(Options::default()).await;
        let fixture = Fixture::new();
        fixture.paired_with(&fake);
        let (runtime, mut events) = fixture.start(config()).await;
        let mut handle = runtime.handle();
        wait_ready(&mut handle, fake.id()).await;
        let id = handle
            .intent(Intent::Read(ReadRequest::ListModels(
                fake.id(),
                query(None),
            )))
            .unwrap();
        let IntentStatus::Completed(IntentReply::Models(first)) = finished(&mut events, id).await
        else {
            panic!("expected a model page");
        };
        let sent = fake
            .expect(|seen| match seen {
                Seen::Frame {
                    body: ClientBody::ListModels(list),
                    ..
                } => Some(list),
                _ => None,
            })
            .await;
        assert_eq!(sent.provider_kind, ProviderKindCode::OPENROUTER);
        assert_eq!(sent.query.as_deref(), Some("gpt"));
        assert_eq!(sent.require, [ModelParamCode::TOOLS]);
        assert_eq!(sent.refresh, RefreshCatalog::REFRESH);
        assert_eq!(sent.limit, 1);
        assert_eq!(first.total, 2);
        assert_eq!(first.models[0].id, MODELS[0]);
        assert_eq!(first.models[0].context_length, Some(200_000));
        assert_eq!(first.models[0].pricing.completion, PriceView::Free);
        let id = handle
            .intent(Intent::Read(ReadRequest::ListModels(
                fake.id(),
                query(first.next.clone()),
            )))
            .unwrap();
        let IntentStatus::Completed(IntentReply::Models(second)) = finished(&mut events, id).await
        else {
            panic!("expected the second page");
        };
        assert_eq!(second.models[0].id, MODELS[1]);
        assert!(second.next.is_none());
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn update_profile_is_sent_with_its_settings_and_answers_the_new_revision() {
    bounded(async {
        let mut fake = FakeMaster::start(Options::default()).await;
        let fixture = Fixture::new();
        fixture.paired_with(&fake);
        let (runtime, mut events) = fixture.start(config()).await;
        let mut handle = runtime.handle();
        wait_ready(&mut handle, fake.id()).await;
        let routing = OpenRouterView {
            fallback_models: vec![String::from("anthropic/claude")],
            sort: Some(SortBy::Price),
            ..OpenRouterView::default()
        };
        let id = handle
            .intent(Intent::Mutate(Mutation::UpdateProfile {
                master: fake.id(),
                profile: PROFILE,
                expected_revision: 3,
                name: None,
                model: Some(String::from("openai/gpt-5")),
                base_url: BaseUrlChange::Keep,
                params: None,
                openrouter: Some(Box::new(routing.clone())),
            }))
            .unwrap();
        let IntentStatus::Completed(IntentReply::Profile(profile, _)) =
            finished(&mut events, id).await
        else {
            panic!("expected the updated profile");
        };
        let sent = fake
            .expect(|seen| match seen {
                Seen::Frame {
                    body: ClientBody::UpdateProfile(update),
                    ..
                } => Some(update),
                _ => None,
            })
            .await;
        assert_eq!(sent.profile_id, PROFILE);
        assert_eq!(sent.expected_revision, 3);
        assert_eq!(sent.model.as_deref(), Some("openai/gpt-5"));
        assert!(sent.params.is_none());
        let settings = sent.openrouter.unwrap();
        assert_eq!(settings.fallback_models, ["anthropic/claude"]);
        assert_eq!(settings.sort, Some(SortByCode::PRICE));
        assert_eq!(profile.revision, 4);
        assert_eq!(profile.model, "openai/gpt-5");
        assert_eq!(
            profile.provider,
            ProviderView::OpenRouter(Box::new(routing))
        );
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}
