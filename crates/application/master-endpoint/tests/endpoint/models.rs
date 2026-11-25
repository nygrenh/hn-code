//! `ListModels`: conversion, paging, filters, the unavailable catalogue and bounds.

use std::sync::Mutex;

use agent::{
    CatalogDate, CatalogModelId, CatalogModelName, Modality, ModalitySet, ModelCatalog,
    ModelCatalogSource, ModelDescriptor, ModelParam, ModelPricing, ReasoningEffortName,
    ReasoningEfforts, ReasoningSupport, SupportedParams,
    re_exports::{BoxFuture, CancellationToken, PicoUsd, Price, Timestamp},
};
use protocol::{
    Body, CatalogStale, ClientBody, Codec, Corr, ErrorCode, ErrorDetail, FrameFlags, FrameHeader,
    FrameHeaderParts, HEADER_LEN, Kind, ListModels, MAX_BODY, MAX_MODEL_PAGE, ModalityCode,
    ModelPage, ModelParamCode, PageReset, PageToken, PriceKind, PriceW, ProviderKindCode,
    ReasoningBudgetSupport, ReasoningLevel, ReasoningRequirement, RefreshCatalog, ServerBody,
    SubId, UnavailableWhat, WireBytes, WireCodec, WireError,
};

use crate::{
    client::{Client, error},
    fixture::{Master, bounded},
};

/// A catalogue source serving the models it holds; `None` fails every fetch.
#[derive(Default)]
pub(crate) struct FakeCatalog {
    models: Mutex<Option<Vec<ModelDescriptor>>>,
}

impl FakeCatalog {
    pub(crate) fn serve(&self, models: Vec<ModelDescriptor>) {
        *self.models.lock().unwrap() = Some(models);
    }
}

impl ModelCatalogSource for FakeCatalog {
    fn fetch(
        &self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<ModelCatalog, agent::Error>> {
        let models = self.models.lock().unwrap().clone();
        Box::pin(async move {
            match models {
                Some(models) => ModelCatalog::try_new(models, 0),
                None => Err(agent::Error::new(
                    agent::ErrorKind::Unavailable,
                    "fake catalogue unavailable",
                )),
            }
        })
    }
}

pub(crate) fn model(id: &str, tools: bool) -> ModelDescriptor {
    let mut supported = SupportedParams::from(ModelParam::Temperature).with(ModelParam::TopK);
    if tools {
        supported = supported.with(ModelParam::Tools);
    }
    ModelDescriptor {
        id: CatalogModelId::try_new(id).unwrap(),
        name: CatalogModelName::try_new(format!("Name {id}")).unwrap(),
        context_length: Some(200_000),
        max_completion_tokens: Some(8_192),
        pricing: ModelPricing {
            prompt: Price::Fixed(PicoUsd::from_pico(3_000_000)),
            completion: Price::Free,
            input_cache_read: Some(Price::Dynamic),
            input_cache_write: None,
            internal_reasoning: None,
            request: None,
        },
        supported,
        reasoning: Some(ReasoningSupport {
            mandatory: true,
            efforts: ReasoningEfforts::from(ReasoningEffortName::High)
                .with(ReasoningEffortName::Minimal),
            supports_budget: true,
        }),
        input_modalities: ModalitySet::from(Modality::Text).with(Modality::Image),
        expires_on: Some(CatalogDate::try_new(2027, 2, 28).unwrap()),
        created: Timestamp::from_unix_millis(0).unwrap(),
    }
}

fn list(kind: ProviderKindCode, limit: u16, after: Option<PageToken>) -> ListModels {
    ListModels {
        provider_kind: kind,
        query: None,
        require: Vec::new(),
        refresh: RefreshCatalog::CACHED,
        after,
        limit,
    }
}

async fn fetch_page(client: &mut Client, request: ListModels) -> ModelPage {
    match client.request(ClientBody::ListModels(request)).await {
        ServerBody::ModelPage(page) => page,
        other => panic!("expected a model page, got {other:?}"),
    }
}

async fn rejected(client: &mut Client, request: ListModels) -> WireError {
    error(client.request(ClientBody::ListModels(request)).await)
}

fn invalid_field(error: &WireError) -> String {
    assert_eq!(error.code, ErrorCode::INVALID_REQUEST, "{error:?}");
    match error.detail().unwrap() {
        Some(ErrorDetail::InvalidRequest { field, .. }) => field,
        other => panic!("expected an invalid request, got {other:?}"),
    }
}

/// Sends a JSON `ListModels` whose `limit` the client's own validation would refuse.
async fn out_of_bounds_limit(client: &mut Client, corr: u32, limit: &str) -> WireError {
    let parts = FrameHeaderParts {
        flags: FrameFlags::empty(),
        corr: Corr(corr),
        sub: SubId(0),
    };
    let body = ClientBody::ListModels(list(ProviderKindCode::OPENROUTER, 10, None));
    let encoded = codec_json::JsonCodec
        .encode(parts, &Body::Client(body), MAX_BODY)
        .unwrap()
        .into_vec();
    let json = String::from_utf8(encoded[HEADER_LEN..].to_vec()).unwrap();
    assert!(json.contains("\"limit\":10"), "{json}");
    let json = json.replace("\"limit\":10", &format!("\"limit\":{limit}"));
    let header = FrameHeader {
        flags: FrameFlags::empty(),
        kind: Kind::LIST_MODELS,
        corr: Corr(corr),
        sub: SubId(0),
        len: u32::try_from(json.len()).unwrap(),
    };
    let mut frame = header.to_bytes().to_vec();
    frame.extend_from_slice(json.as_bytes());
    client.send_plain(frame).await;
    error(client.reply(Corr(corr)).await)
}

fn ids(page: &ModelPage) -> Vec<String> {
    page.models.iter().map(|model| model.id.clone()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_catalogue_page_converts_every_field_in_both_codecs() {
    bounded(async {
        let master = Master::start().await;
        master.catalog.serve(vec![model("a/one", true)]);
        for codec in [WireCodec::Json, WireCodec::Postcard] {
            let mut client = Client::paired(&master, codec).await;
            let page = fetch_page(
                &mut client,
                list(ProviderKindCode::OPENROUTER, MAX_MODEL_PAGE, None),
            )
            .await;
            assert_eq!(page.total, 1);
            assert_eq!(page.next, None);
            assert_eq!(page.stale, CatalogStale::FRESH);
            assert_eq!(page.reset, PageReset::CONTINUED);
            let info = &page.models[0];
            assert_eq!(info.id, "a/one");
            assert_eq!(info.name, "Name a/one");
            assert_eq!(info.context_length, Some(200_000));
            assert_eq!(info.max_completion_tokens, Some(8_192));
            assert_eq!(
                info.prompt_pico_usd,
                PriceW {
                    kind: PriceKind::FIXED,
                    pico_usd: 3_000_000
                }
            );
            assert_eq!(info.completion_pico_usd.kind, PriceKind::FREE);
            assert_eq!(
                info.cache_read_pico_usd.map(|price| price.kind),
                Some(PriceKind::DYNAMIC)
            );
            assert_eq!(info.cache_write_pico_usd, None);
            // TopK has no wire code and is left out.
            assert_eq!(
                info.params,
                vec![ModelParamCode::TOOLS, ModelParamCode::TEMPERATURE]
            );
            let reasoning = info.reasoning.as_ref().unwrap();
            assert_eq!(reasoning.mandatory, ReasoningRequirement::MANDATORY);
            assert_eq!(
                reasoning.efforts,
                vec![ReasoningLevel::MINIMAL, ReasoningLevel::HIGH]
            );
            assert_eq!(reasoning.budget, ReasoningBudgetSupport::SUPPORTED);
            assert_eq!(info.input, vec![ModalityCode::TEXT, ModalityCode::IMAGE]);
            assert_eq!(info.expires_on.as_deref(), Some("2027-02-28"));
        }
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pages_chain_through_tokens_and_filters_apply() {
    bounded(async {
        let master = Master::start().await;
        master.catalog.serve(vec![
            model("m/0", true),
            model("m/1", false),
            model("m/2", true),
            model("x/3", true),
            model("m/4", true),
        ]);
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let mut seen = Vec::new();
        let mut after = None;
        loop {
            let page = fetch_page(&mut client, list(ProviderKindCode::OPENROUTER, 2, after)).await;
            assert_eq!(page.total, 5);
            assert!(page.models.len() <= 2);
            seen.extend(ids(&page));
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        assert_eq!(seen, ["m/0", "m/1", "m/2", "x/3", "m/4"]);

        let mut filtered = list(ProviderKindCode::OPENROUTER, 10, None);
        filtered.query = Some(String::from("NAME M/"));
        filtered.require = vec![ModelParamCode::TOOLS];
        let page = fetch_page(&mut client, filtered).await;
        assert_eq!(ids(&page), ["m/0", "m/2", "m/4"]);
        assert_eq!(page.total, 3);

        // A token of another generation restarts at the first page.
        let mut stale = Vec::with_capacity(12);
        stale.extend_from_slice(&7_u64.to_be_bytes());
        stale.extend_from_slice(&3_u32.to_be_bytes());
        let stale = Some(PageToken::new(WireBytes::new(stale)));
        let page = fetch_page(&mut client, list(ProviderKindCode::OPENROUTER, 2, stale)).await;
        assert_eq!(page.reset, PageReset::RESET);
        assert_eq!(ids(&page), ["m/0", "m/1"]);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_kind_without_a_catalogue_or_a_failed_first_fetch_is_unavailable() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Json).await;
        for kind in [ProviderKindCode::OPENAI, ProviderKindCode::OPENROUTER] {
            let error = rejected(&mut client, list(kind, 10, None)).await;
            assert_eq!(error.code, ErrorCode::UNAVAILABLE);
            assert_eq!(
                error.detail().unwrap(),
                Some(ErrorDetail::Unavailable {
                    what: UnavailableWhat::MODEL_CATALOG
                })
            );
        }
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn malformed_list_requests_are_invalid() {
    bounded(async {
        let master = Master::start().await;
        master.catalog.serve(vec![model("m/0", true)]);
        let mut client = Client::paired(&master, WireCodec::Json).await;
        for (corr, limit) in [(901, "0"), (902, "41")] {
            let error = out_of_bounds_limit(&mut client, corr, limit).await;
            assert_eq!(error.code, ErrorCode::INVALID_REQUEST, "{error:?}");
        }
        let error = rejected(&mut client, list(ProviderKindCode::new(99), 10, None)).await;
        assert_eq!(invalid_field(&error), "provider_kind");

        let short = Some(PageToken::new(WireBytes::new(vec![1, 2, 3])));
        let error = rejected(&mut client, list(ProviderKindCode::OPENROUTER, 10, short)).await;
        assert_eq!(invalid_field(&error), "after");

        let mut unknown = list(ProviderKindCode::OPENROUTER, 10, None);
        unknown.require = vec![ModelParamCode::new(999)];
        let error = rejected(&mut client, unknown).await;
        assert_eq!(invalid_field(&error), "require");

        let mut refresh = list(ProviderKindCode::OPENROUTER, 10, None);
        refresh.refresh = RefreshCatalog::new(9);
        let error = rejected(&mut client, refresh).await;
        assert_eq!(invalid_field(&error), "refresh");

        let mut control = list(ProviderKindCode::OPENROUTER, 10, None);
        control.query = Some(String::from("a\u{7}b"));
        let error = rejected(&mut client, control).await;
        assert_eq!(invalid_field(&error), "query");
        master.stop().await;
    })
    .await;
}
