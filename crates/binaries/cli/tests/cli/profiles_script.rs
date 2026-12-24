//! The fake master's profiles and model catalogue.

use client_state::re_exports::ProfileId;
use protocol::{
    CatalogStale, ClientBody, Corr, HasSecret, LocalModelListStatus, LocalModelW, LocalModels,
    ModelInfoW, ModelPage, ModelParamCode, OpenRouterSettingsW, PageReset, PageToken,
    PreconditionCurrent, PriceKind, PriceW, ProfileInfo, ProfileList, ProfileParamsW,
    ProfileUpdated, ProviderKindCode, Replayed, ServerBody, SortByCode, SubId, UnixMillis,
    WireActor, WireBytes,
};

use crate::fake::{Reply, Seen, Shared};

pub(crate) const PROFILE: ProfileId = ProfileId::from_bytes([5; 16]);
/// An OpenRouter profile at `ROUTED_REVISION` with one fallback and a sort.
pub(crate) const ROUTED: ProfileId = ProfileId::from_bytes([7; 16]);
pub(crate) const ROUTED_REVISION: u32 = 2;
/// Catalogue models in upstream order; pages hold at most two.
pub(crate) const MODELS: [&str; 3] = ["openai/gpt-5", "anthropic/claude", "google/gemini"];

/// The model server of every profile here.
pub(crate) fn server() -> protocol::re_exports::ServerAddress {
    protocol::re_exports::ServerAddress::of_url("http://localhost:1").expect("server")
}

fn profile(has_secret: bool) -> ProfileInfo {
    ProfileInfo {
        profile_id: PROFILE,
        name: String::from("default"),
        provider_kind: ProviderKindCode::OPENAI,
        model: String::from("gpt"),
        base_url: None,
        server: server(),
        params: ProfileParamsW::default(),
        openrouter: None,
        has_secret: if has_secret {
            HasSecret::Yes
        } else {
            HasSecret::No
        },
        used_by_sessions: 0,
        revision: 1,
        updated_by: WireActor::Master,
        updated_at_ms: UnixMillis(1_000),
        ext: Vec::new(),
    }
}

fn routed() -> ProfileInfo {
    ProfileInfo {
        profile_id: ROUTED,
        name: String::from("routed"),
        provider_kind: ProviderKindCode::OPENROUTER,
        model: String::from("openai/gpt-5"),
        openrouter: Some(OpenRouterSettingsW {
            fallback_models: vec![String::from("anthropic/claude")],
            sort: Some(SortByCode::PRICE),
            ..OpenRouterSettingsW::default()
        }),
        revision: ROUTED_REVISION,
        ..profile(true)
    }
}

fn price(pico_usd: u64) -> PriceW {
    PriceW {
        kind: PriceKind::FIXED,
        pico_usd,
    }
}

fn model(id: &str) -> ModelInfoW {
    ModelInfoW {
        id: id.to_owned(),
        name: id.to_owned(),
        context_length: Some(200_000),
        max_completion_tokens: Some(32_000),
        prompt_pico_usd: price(1_250_000),
        completion_pico_usd: price(10_000_000),
        cache_read_pico_usd: None,
        cache_write_pico_usd: None,
        reasoning_pico_usd: None,
        request_pico_usd: None,
        params: vec![ModelParamCode::TOOLS, ModelParamCode::REASONING],
        reasoning: None,
        input: Vec::new(),
        expires_on: None,
        ext: Vec::new(),
    }
}

/// Page `n` (from 0) of the catalogue, two models each.
fn page(n: usize) -> ModelPage {
    let models: Vec<ModelInfoW> = MODELS
        .iter()
        .skip(n * 2)
        .take(2)
        .map(|id| model(id))
        .collect();
    let next = (n * 2 + 2 < MODELS.len()).then(|| PageToken::new(WireBytes::new(vec![1])));
    ModelPage {
        models,
        next,
        total: MODELS.len() as u32,
        generation: 1,
        fetched_at_ms: UnixMillis(5_000),
        stale: CatalogStale::FRESH,
        reset: PageReset::CONTINUED,
        ext: Vec::new(),
    }
}

fn note(shared: &Shared, seen: Seen) {
    shared.seen.lock().unwrap().push(seen);
}

/// Replies to profile and catalogue kinds; `None` for any other kind.
pub(crate) fn respond(shared: &Shared, corr: Corr, body: &ClientBody) -> Option<Vec<Reply>> {
    let reply = match body {
        ClientBody::AddProfile(add) => {
            if let Some(secret) = &add.secret {
                shared
                    .secrets
                    .lock()
                    .unwrap()
                    .push(secret.expose().to_vec());
            }
            note(
                shared,
                Seen::AddProfile {
                    kind: add.provider_kind,
                    params: add.params,
                    openrouter: add.openrouter.clone(),
                },
            );
            let mut added = profile(add.secret.is_some());
            added.provider_kind = add.provider_kind;
            added.params = add.params;
            added.openrouter.clone_from(&add.openrouter);
            ServerBody::ProfileUpdated(ProfileUpdated {
                profile: added,
                replayed: Replayed::No,
            })
        }
        ClientBody::UpdateProfile(update) => {
            note(shared, Seen::UpdateProfile(Box::new(update.clone())));
            let mut current = if update.profile_id == ROUTED {
                routed()
            } else {
                profile(true)
            };
            if update.expected_revision != current.revision {
                return Some(vec![(
                    corr,
                    SubId(0),
                    crate::queue_script::precondition(
                        &PreconditionCurrent::Revision(current.revision),
                        "profile revision is stale",
                    ),
                )]);
            }
            if let Some(model) = &update.model {
                current.model.clone_from(model);
            }
            if let Some(params) = &update.params {
                current.params = *params;
            }
            if let Some(settings) = &update.openrouter {
                current.openrouter = Some(settings.clone());
            }
            current.revision += 1;
            ServerBody::ProfileUpdated(ProfileUpdated {
                profile: current,
                replayed: Replayed::No,
            })
        }
        ClientBody::SetProfileSecret(set) => {
            shared
                .secrets
                .lock()
                .unwrap()
                .push(set.secret.expose().to_vec());
            note(shared, Seen::SetProfileSecret(set.profile_id));
            let mut current = if set.profile_id == ROUTED {
                routed()
            } else {
                profile(true)
            };
            current.revision += 1;
            ServerBody::ProfileUpdated(ProfileUpdated {
                profile: current,
                replayed: Replayed::No,
            })
        }
        ClientBody::ListProfiles(_) => ServerBody::ProfileList(ProfileList {
            profiles: vec![profile(true), routed()],
            title_profile: None,
            servers: vec![shared.server.lock().unwrap().clone()],
        }),
        ClientBody::SetModelServer(set) => {
            note(shared, Seen::SetServer(set.server.clone()));
            shared.server.lock().unwrap().clone_from(&set.server);
            ServerBody::ModelServerInfo(protocol::ModelServerInfo {
                server: set.server.clone(),
            })
        }
        ClientBody::GetSessionDefaults(_) => {
            ServerBody::SessionDefaultsInfo(protocol::SessionDefaultsInfo {
                defaults: *shared.defaults.lock().unwrap(),
            })
        }
        ClientBody::SetSessionDefaults(set) => {
            note(shared, Seen::SetDefaults(set.defaults));
            *shared.defaults.lock().unwrap() = set.defaults;
            ServerBody::SessionDefaultsInfo(protocol::SessionDefaultsInfo {
                defaults: set.defaults,
            })
        }
        ClientBody::ListModels(list) => {
            note(shared, Seen::ListModels(list.clone()));
            ServerBody::ModelPage(page(usize::from(list.after.is_some())))
        }
        ClientBody::ListLocalModels(list) => {
            note(shared, Seen::ListLocalModels(list.profile_id));
            ServerBody::LocalModels(LocalModels {
                profile_id: list.profile_id,
                profile_revision: 1,
                configured_model: String::from("gpt"),
                status: LocalModelListStatus::LISTED,
                models: vec![LocalModelW {
                    id: String::from("gpt-latest"),
                    context_window_tokens: Some(262_144),
                }],
            })
        }
        _ => return None,
    };
    Some(vec![(corr, SubId(0), reply)])
}
