//! The fake master's model catalogue and profile edits.

use id_base::ProfileId;
use protocol::{
    CatalogStale, ClientBody, Corr, HasSecret, ModelInfoW, ModelPage, ModelParamCode, PageReset,
    PageToken, PriceKind, PriceW, ProfileInfo, ProfileUpdated, ProviderKindCode, ServerBody, SubId,
    UnixMillis, WireActor, WireBytes,
};

/// The profile every edit answers with.
pub(crate) const PROFILE: ProfileId = ProfileId::from_bytes([60; 16]);
/// Catalogue models, two pages of one.
pub(crate) const MODELS: [&str; 2] = ["openai/gpt-5", "anthropic/claude"];

fn model(id: &str) -> ModelInfoW {
    ModelInfoW {
        id: id.to_owned(),
        name: id.to_owned(),
        context_length: Some(200_000),
        max_completion_tokens: None,
        prompt_pico_usd: PriceW {
            kind: PriceKind::FIXED,
            pico_usd: 1_250_000,
        },
        completion_pico_usd: PriceW {
            kind: PriceKind::FREE,
            pico_usd: 0,
        },
        cache_read_pico_usd: None,
        cache_write_pico_usd: None,
        reasoning_pico_usd: None,
        request_pico_usd: None,
        params: vec![ModelParamCode::TOOLS],
        reasoning: None,
        input: Vec::new(),
        expires_on: None,
        ext: Vec::new(),
    }
}

/// Replies to catalogue reads and profile edits; `None` for any other kind.
pub(crate) fn respond(corr: Corr, body: &ClientBody) -> Option<Vec<(Corr, SubId, ServerBody)>> {
    let reply = match body {
        ClientBody::ListModels(list) => {
            let first = list.after.is_none();
            ServerBody::ModelPage(ModelPage {
                models: vec![model(MODELS[usize::from(!first)])],
                next: first.then(|| PageToken::new(WireBytes::new(vec![1]))),
                total: 2,
                generation: 4,
                fetched_at_ms: UnixMillis(5_000),
                stale: CatalogStale::FRESH,
                reset: PageReset::CONTINUED,
                ext: Vec::new(),
            })
        }
        ClientBody::UpdateProfile(update) => ServerBody::ProfileUpdated(ProfileUpdated {
            profile: ProfileInfo {
                profile_id: update.profile_id,
                name: update.name.clone().unwrap_or_else(|| String::from("p")),
                provider_kind: ProviderKindCode::OPENROUTER,
                model: update.model.clone().unwrap_or_else(|| String::from("m")),
                base_url: None,
                server: protocol::re_exports::ServerAddress::of_url("http://localhost:1")
                    .expect("server"),
                params: update.params.unwrap_or_default(),
                openrouter: Some(update.openrouter.clone().unwrap_or_default()),
                has_secret: HasSecret::Yes,
                used_by_sessions: 0,
                revision: update.expected_revision + 1,
                updated_by: WireActor::Master,
                updated_at_ms: UnixMillis(6_000),
                ext: Vec::new(),
            },
            replayed: protocol::Replayed::No,
        }),
        _ => return None,
    };
    Some(vec![(corr, SubId(0), reply)])
}
