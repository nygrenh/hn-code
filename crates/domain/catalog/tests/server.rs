//! Which server a profile uses, and the settings a server starts with.
use hn_code_catalog::{
    Actor, BaseUrl, ChangeSeq, ModelName, ModelProfile, ModelProfileParts, ModelServer,
    OpenRouterSettings, ProfileName, ProfileParams, ProviderSettings, QueueOrder, Revision,
    SecretState,
    re_exports::{ProfileId, ServerAddress, Timestamp},
};

fn profile(provider: ProviderSettings, base_url: Option<&str>) -> ModelProfile {
    let at = Timestamp::from_unix_millis(1).expect("timestamp");
    ModelProfile::from_parts(ModelProfileParts {
        profile_id: ProfileId::from_bytes([1; 16]),
        name: ProfileName::try_from("p").expect("name"),
        provider,
        model: ModelName::try_from("m").expect("model"),
        base_url: base_url.map(|url| BaseUrl::try_from(url).expect("url")),
        params: ProfileParams::default(),
        secret: SecretState::None,
        created_by: Actor::Master,
        created_at: at,
        updated_by: Actor::Master,
        updated_at: at,
        revision: Revision::MIN,
        change_seq: ChangeSeq::MIN,
    })
    .expect("profile")
}

#[test]
fn a_profile_names_the_server_it_reaches() {
    let router = || OpenRouterSettings::default().into();
    for (provider, base_url, server) in [
        (ProviderSettings::OpenAi, None, "https://api.openai.com"),
        (router(), None, "https://openrouter.ai"),
        (
            ProviderSettings::OpenAi,
            Some("https://openrouter.ai/api/v1"),
            "https://openrouter.ai",
        ),
        (
            ProviderSettings::OpenAi,
            Some("http://127.0.0.1:8080/v1"),
            "http://localhost:8080",
        ),
    ] {
        assert_eq!(profile(provider, base_url).server().as_str(), server);
    }
}

#[test]
fn private_servers_start_with_one_request_and_patience() {
    let defaults = |url| {
        let server = ModelServer::with_defaults(ServerAddress::of_url(url).expect("address"));
        assert_eq!(server.settings.order, QueueOrder::ToEnd);
        (
            server.settings.requests_at_once.map(|limit| limit.get()),
            server.settings.first_token.get(),
        )
    };
    assert_eq!(defaults("http://gpubox:8080"), (Some(1), 1800));
    assert_eq!(defaults("https://api.openai.com"), (None, 60));
}
