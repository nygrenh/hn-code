//! The model catalogue in the profile form: searched once typing pauses,
//! answered pages listed, picks prefill limits, stale answers dropped.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::{Duration, Instant};

use client_state::re_exports::Timestamp;
use client_state::view::{
    CatalogFreshness, CatalogRefresh, ClientEvent, Intent, IntentFailure, IntentId, IntentReply,
    IntentStatus, ModelPageView, ModelParam, ModelPricingView, ModelView, ModelsQuery, PageReset,
    PriceView, ProviderKind, ReadRequest, WindowSource,
};

use crate::app::{App, Message};
use crate::profiles::{ModelSearch, Picker, ProfilesMsg};

use super::openrouter::openrouter;
use super::profiles::openai;
use super::{Recorder, demo, reply};

fn pm(app: &mut App, m: ProfilesMsg) {
    drop(app.update(Message::Profiles(m)));
}

pub(super) fn model(id: &str, context: u32) -> ModelView {
    ModelView {
        id: id.into(),
        name: format!("{id} name"),
        context_length: Some(context),
        max_completion_tokens: Some(context / 4),
        pricing: ModelPricingView {
            prompt: PriceView::Free,
            completion: PriceView::Dynamic,
            cache_read: None,
            cache_write: None,
            reasoning: None,
            request: None,
        },
        params: vec![ModelParam::Tools],
        reasoning: None,
        input: vec![],
        expires_on: None,
    }
}

fn page(models: Vec<ModelView>, reset: PageReset, freshness: CatalogFreshness) -> ModelPageView {
    ModelPageView {
        total: 99,
        models,
        next: None,
        generation: 1,
        fetched_at: Timestamp::from_unix_millis(1_700_000_000_000).unwrap(),
        freshness,
        reset,
    }
}

fn later() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

/// The sent catalogue reads.
fn reads(recorder: &Recorder) -> Vec<(IntentId, ModelsQuery)> {
    recorder
        .take()
        .into_iter()
        .filter_map(|(id, intent)| match intent {
            Intent::Read(ReadRequest::ListModels(_, query)) => Some((id, query)),
            _ => None,
        })
        .collect()
}

/// The demo with the form open on OpenRouter and the model field typed.
fn typed(text: &str) -> (App, std::sync::Arc<Recorder>) {
    let (mut app, recorder) = demo();
    super::profiles::add(&mut app);
    pm(&mut app, ProfilesMsg::Kind(openrouter()));
    pm(&mut app, ProfilesMsg::Query(text.into()));
    (app, recorder)
}

#[test]
fn typing_searches_once_it_pauses_for_tool_models() {
    let (mut app, recorder) = typed(" claude ");
    // Not before the pause.
    pm(&mut app, ProfilesMsg::Tick(Instant::now()));
    assert!(reads(&recorder).is_empty());
    pm(&mut app, ProfilesMsg::Tick(later()));
    let sent = reads(&recorder);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let query = &sent[0].1;
    assert_eq!(query.provider, ProviderKind::OpenRouter);
    assert_eq!(query.text.as_deref(), Some("claude"));
    assert_eq!(query.require, vec![ModelParam::Tools]);
    assert_eq!(query.refresh, CatalogRefresh::Cached);
    assert!(query.after.is_none());
    // Sent once.
    pm(&mut app, ProfilesMsg::Tick(later()));
    assert!(reads(&recorder).is_empty());
}

#[test]
fn an_answer_is_listed_and_a_pick_prefills_limits() {
    let (mut app, recorder) = typed("x");
    pm(&mut app, ProfilesMsg::Tick(later()));
    let (id, _) = reads(&recorder).remove(0);
    let models = vec![model("a/one", 128_000), model("b/two", 1_000_000)];
    let answer = page(
        models.clone(),
        PageReset::Continued,
        CatalogFreshness::Stale,
    );
    reply(&mut app, id, IntentReply::Models(Box::new(answer)));
    let search = &&app.layers.profiles().unwrap().search;
    assert_eq!(search.models, models);
    assert_eq!(search.total, 99);
    assert!(search.stale && search.asked.is_none());
    drop(app.view());

    pm(&mut app, ProfilesMsg::PickModel("b/two".into()));
    pm(&mut app, ProfilesMsg::AddFallback("a/one".into()));
    pm(&mut app, ProfilesMsg::AddFallback("a/one".into()));
    let form = app.layers.profiles().unwrap();
    assert_eq!(form.model, "b/two");
    assert_eq!(form.params.context_window, "1000000");
    assert_eq!(form.params.window_source, WindowSource::Catalogue);
    assert_eq!(form.params.max_output, "250000");
    assert_eq!(form.routing.fallbacks, "a/one");
    assert!(form.search.due.is_none() && form.picked_model().is_some());
    drop(app.view());

    let window = |app: &App| {
        let params = &app.layers.profiles().unwrap().params;
        (params.context_window.clone(), params.window_source)
    };
    pm(&mut app, ProfilesMsg::PickModel("a/one".into()));
    assert_eq!(window(&app), ("128000".into(), WindowSource::Catalogue));
    pm(&mut app, ProfilesMsg::Model("c/typed".into()));
    assert_eq!(window(&app).0, "");
    let own = crate::profiles::ParamsMsg::ContextWindow("4096".into());
    pm(&mut app, ProfilesMsg::Params(own));
    pm(&mut app, ProfilesMsg::PickModel("b/two".into()));
    assert_eq!(window(&app), ("4096".into(), WindowSource::User));
}

#[test]
fn only_the_latest_read_is_applied() {
    let (mut app, recorder) = typed("first");
    pm(&mut app, ProfilesMsg::Tick(later()));
    let (old, _) = reads(&recorder).remove(0);
    pm(&mut app, ProfilesMsg::Query("second".into()));
    pm(&mut app, ProfilesMsg::Tick(later()));
    let (new, query) = reads(&recorder).remove(0);
    assert_eq!(query.text.as_deref(), Some("second"));
    let stale = page(
        vec![model("old/one", 1)],
        PageReset::Continued,
        CatalogFreshness::Fresh,
    );
    reply(&mut app, old, IntentReply::Models(Box::new(stale)));
    assert!(app.layers.profiles().unwrap().search.models.is_empty());
    let fresh = page(
        vec![model("new/one", 1)],
        PageReset::Continued,
        CatalogFreshness::Fresh,
    );
    reply(&mut app, new, IntentReply::Models(Box::new(fresh)));
    assert_eq!(
        app.layers.profiles().unwrap().search.models[0].id,
        "new/one"
    );
}

#[test]
fn a_failed_read_shows_in_the_list_not_as_a_notice() {
    let (mut app, recorder) = typed("x");
    pm(&mut app, ProfilesMsg::Tick(later()));
    let (id, _) = reads(&recorder).remove(0);
    let status = IntentStatus::Failed(IntentFailure::NotConnected);
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status,
        action: None,
    })));
    let search = &&app.layers.profiles().unwrap().search;
    assert!(search.failed.is_some() && search.asked.is_none());
    assert!(app.feedback.is_empty());
    drop(app.view());
}

#[test]
fn refresh_and_all_models_change_the_query() {
    let (mut app, recorder) = typed("");
    pm(&mut app, ProfilesMsg::AllModels(Picker::Primary, true));
    pm(&mut app, ProfilesMsg::Tick(later()));
    let (_, query) = reads(&recorder).remove(0);
    assert!(query.require.is_empty() && query.text.is_none());
    pm(&mut app, ProfilesMsg::RefreshModels(Picker::Primary));
    let (_, query) = reads(&recorder).remove(0);
    assert_eq!(query.refresh, CatalogRefresh::Refresh);
    // Without a continuation there is nothing more to ask for.
    pm(&mut app, ProfilesMsg::MoreModels(Picker::Primary));
    assert!(reads(&recorder).is_empty());
}

#[test]
fn an_openai_form_never_reads_the_catalogue() {
    let (mut app, recorder) = demo();
    super::profiles::add(&mut app);
    pm(&mut app, ProfilesMsg::Kind(openai()));
    pm(&mut app, ProfilesMsg::Query("gpt".into()));
    pm(&mut app, ProfilesMsg::Tick(later()));
    pm(&mut app, ProfilesMsg::RefreshModels(Picker::Primary));
    assert!(reads(&recorder).is_empty());
    assert!(app.layers.profiles().unwrap().search.due.is_none());
}

#[test]
fn a_continued_page_appends_and_a_reset_page_replaces() {
    let mut search = ModelSearch::default();
    let fresh = CatalogFreshness::Fresh;
    search.apply(
        false,
        &page(vec![model("a", 1)], PageReset::Continued, fresh),
    );
    search.apply(
        true,
        &page(vec![model("b", 1)], PageReset::Continued, fresh),
    );
    let ids = |s: &ModelSearch| s.models.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&search), ["a", "b"]);
    // A newer catalogue restarted paging: earlier pages go.
    search.apply(true, &page(vec![model("c", 1)], PageReset::Reset, fresh));
    assert_eq!(ids(&search), ["c"]);
    // A first page always replaces.
    search.apply(
        false,
        &page(vec![model("d", 1)], PageReset::Continued, fresh),
    );
    assert_eq!(ids(&search), ["d"]);
}

#[test]
fn an_overlong_search_text_lists_unfiltered() {
    let search = ModelSearch::default();
    let query = search.query(
        ProviderKind::OpenRouter,
        &"x".repeat(65),
        CatalogRefresh::Cached,
        false,
    );
    assert!(query.text.is_none());
    let query = search.query(
        ProviderKind::OpenRouter,
        &"x".repeat(64),
        CatalogRefresh::Cached,
        false,
    );
    assert_eq!(query.text.map(|t| t.len()), Some(64));
}

#[test]
fn the_primary_and_fallback_pickers_keep_separate_answers() {
    let (mut app, recorder) = typed("primary");
    pm(&mut app, ProfilesMsg::FallbackQuery("fallback".into()));
    pm(&mut app, ProfilesMsg::Tick(later()));
    let sent = reads(&recorder);
    assert_eq!(sent.len(), 2);
    let primary = sent
        .iter()
        .find(|(_, query)| query.text.as_deref() == Some("primary"))
        .unwrap()
        .0;
    let fallback = sent
        .iter()
        .find(|(_, query)| query.text.as_deref() == Some("fallback"))
        .unwrap()
        .0;
    let answer = |id| {
        IntentReply::Models(Box::new(page(
            vec![model(id, 128_000)],
            PageReset::Reset,
            CatalogFreshness::Fresh,
        )))
    };
    reply(&mut app, fallback, answer("b/fallback"));
    reply(&mut app, primary, answer("a/primary"));
    let form = app.layers.profiles().unwrap();
    assert_eq!(form.search.models[0].id, "a/primary");
    assert_eq!(form.fallback_search.models[0].id, "b/fallback");
}
