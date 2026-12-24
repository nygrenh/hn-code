//! Model servers: shared by address, kept with their settings, checked on read.
use catalog::{
    Actor, AddProfile, BaseUrl, CatalogEntity, ErrorKind, FirstTokenSecs, MasterStore, ModelName,
    ModelServer, ModelServerSettings, ProfileName, ProfileParams, ProviderSettings, QueueOrder,
    RemoveProfile, RequestsAtOnce, Revision, SecretState, SetModelServer, UpdateProfile,
};
use id_base::{ProfileId, ServerAddress};

use crate::support::{Fixture, at, kind_of};

const LOCAL: &str = "http://localhost:8080";

fn address(url: &str) -> ServerAddress {
    ServerAddress::of_url(url).expect("address")
}

fn change() -> ModelServerSettings {
    ModelServerSettings {
        requests_at_once: Some(RequestsAtOnce::try_from(3).expect("requests")),
        order: QueueOrder::TakeTurns,
        first_token: FirstTokenSecs::try_from(7).expect("seconds"),
    }
}

async fn add(fixture: &Fixture, n: u8, base_url: Option<&str>) {
    let profile = AddProfile {
        profile_id: ProfileId::from_bytes([n; 16]),
        name: ProfileName::try_from(format!("profile {n}")).expect("name"),
        provider: ProviderSettings::OpenAi,
        model: ModelName::try_from("m").expect("model"),
        base_url: base_url.map(|url| BaseUrl::try_from(url).expect("url")),
        params: ProfileParams::default(),
        secret: SecretState::None,
        by: Actor::Master,
        at: at(0),
    };
    fixture
        .store
        .add_profile(profile, fixture.write())
        .await
        .expect("add");
}

async fn servers(fixture: &Fixture) -> Vec<ModelServer> {
    fixture.store.list_model_servers().await.expect("list")
}

#[tokio::test]
async fn profiles_with_one_address_share_one_server() {
    let fixture = Fixture::new().await;
    add(&fixture, 1, Some("http://127.0.0.1:8080/v1")).await;
    add(&fixture, 2, Some("http://LOCALHOST:8080")).await;
    add(&fixture, 3, None).await;
    assert_eq!(
        servers(&fixture).await,
        [
            ModelServer::with_defaults(address(LOCAL)),
            ModelServer::with_defaults(address("https://api.openai.com")),
        ]
    );
}

#[tokio::test]
async fn settings_count_changes_and_outlive_their_profiles() {
    let fixture = Fixture::new().await;
    add(&fixture, 1, Some(LOCAL)).await;
    let set = SetModelServer {
        address: address(LOCAL),
        settings: change(),
    };
    for _again in 0..2 {
        let server = fixture
            .store
            .set_model_server(set.clone())
            .await
            .expect("set");
        assert_eq!(server.settings, change());
        assert_eq!(
            server.revision,
            Revision::try_from(2_i64).expect("revision")
        );
    }
    let moved = UpdateProfile {
        profile_id: ProfileId::from_bytes([1; 16]),
        expected_revision: Revision::MIN,
        name: None,
        model: None,
        base_url: Some(None),
        params: None,
        provider: None,
        by: Actor::Master,
        at: at(1),
    };
    fixture
        .store
        .update_profile(moved, fixture.write())
        .await
        .expect("move");
    assert_eq!(
        servers(&fixture).await,
        [ModelServer::with_defaults(address(
            "https://api.openai.com"
        ))]
    );
    let removed = RemoveProfile {
        profile_id: ProfileId::from_bytes([1; 16]),
        by: Actor::Master,
        at: at(2),
    };
    fixture
        .store
        .remove_profile(removed, fixture.write())
        .await
        .expect("remove");
    assert!(servers(&fixture).await.is_empty());
    add(&fixture, 2, Some(LOCAL)).await;
    assert_eq!(servers(&fixture).await.first().unwrap().settings, change());
}

#[tokio::test]
async fn an_unknown_server_is_not_found() {
    let fixture = Fixture::new().await;
    let missing = ErrorKind::NotFound {
        entity: CatalogEntity::ModelServer,
    };
    let read = fixture.store.get_model_server(address(LOCAL)).await;
    assert_eq!(kind_of(read), missing);
    let set = SetModelServer {
        address: address(LOCAL),
        settings: change(),
    };
    assert_eq!(kind_of(fixture.store.set_model_server(set).await), missing);
}

#[tokio::test]
async fn a_profile_that_points_at_another_server_is_corrupt() {
    let fixture = Fixture::new().await;
    add(&fixture, 1, Some(LOCAL)).await;
    add(&fixture, 2, None).await;
    let raw = fixture.raw().await;
    sqlx::query!("UPDATE model_profiles SET server_address = 'https://api.openai.com'")
        .execute(raw.pool())
        .await
        .expect("move");
    let read = fixture
        .store
        .get_profile(ProfileId::from_bytes([1; 16]))
        .await;
    assert_eq!(
        kind_of(read),
        ErrorKind::Corrupt {
            entity: CatalogEntity::Profile,
            detail: "server_address"
        }
    );
}
