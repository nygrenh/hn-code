//! Profiles: uniqueness, revisions, credentials and the in-use rule.
use catalog::{
    Actor, AddProfile, BaseUrl, CatalogEntity, ContextWindow, ContextWindowTokens,
    CreateSessionFinish, CredentialRef, ErrorKind, MasterProfileSelection, MasterStore, ModelName,
    Permission, Precondition, ProfileName, ProfileParams, ProviderSettings, ReasoningConfig,
    ReasoningEffort, RemoveProfile, Revision, SecretState, SessionDefaults, SessionMode,
    SetProfileCredential, TemperatureMilli, TombstoneTarget, UpdateProfile, WindowSource,
};
use id_base::ProfileId;

use crate::support::{Fixture, at, kind_of, limit, session_id, summary};

fn add(n: u8) -> AddProfile {
    AddProfile {
        profile_id: profile_id(n),
        name: ProfileName::try_from(format!("profile {n}")).expect("name"),
        provider: ProviderSettings::OpenAi,
        model: ModelName::try_from("gpt").expect("model"),
        base_url: Some(BaseUrl::try_from("https://example.test").expect("url")),
        params: ProfileParams {
            temperature_milli: Some(TemperatureMilli::try_from(700_u16).expect("temperature")),
            reasoning: ReasoningConfig::Effort(ReasoningEffort::High),
            ..ProfileParams::default()
        },
        secret: SecretState::None,
        by: Actor::Master,
        at: at(0),
    }
}

fn credential(n: u8) -> SetProfileCredential {
    SetProfileCredential {
        profile_id: profile_id(n),
        credential: CredentialRef::for_profile(profile_id(n)),
        by: Actor::Master,
        at: at(10),
    }
}

fn profile_id(n: u8) -> ProfileId {
    ProfileId::from_bytes([n; 16])
}

fn remove(n: u8) -> RemoveProfile {
    RemoveProfile {
        profile_id: profile_id(n),
        by: Actor::Master,
        at: at(20),
    }
}

fn update(n: u8, revision: i64) -> UpdateProfile {
    UpdateProfile {
        profile_id: profile_id(n),
        expected_revision: Revision::try_from(revision).expect("revision"),
        name: None,
        model: Some(ModelName::try_from("newer").expect("model")),
        base_url: Some(None),
        params: None,
        provider: None,
        by: Actor::Master,
        at: at(30),
    }
}

fn in_use(count: u32) -> ErrorKind {
    ErrorKind::PreconditionFailed {
        reason: Precondition::ProfileInUse { count },
    }
}

#[tokio::test]
async fn context_window_sources_round_trip_and_clear_together() {
    let fixture = Fixture::new().await;
    for (n, source) in [
        (1, WindowSource::User),
        (2, WindowSource::Catalogue),
        (3, WindowSource::Server),
    ] {
        let mut command = add(n);
        let window = Some(ContextWindow {
            tokens: ContextWindowTokens::try_from(8_192_u32).expect("tokens"),
            source,
        });
        command.params.context_window = window;
        fixture
            .store
            .add_profile(command, fixture.write())
            .await
            .expect("add");
        let loaded = fixture.store.get_profile(profile_id(n)).await.expect("get");
        assert_eq!(loaded.parts().params.context_window, window);

        let mut change = update(n, 1);
        change.params = Some(ProfileParams::default());
        fixture
            .store
            .update_profile(change, fixture.write())
            .await
            .expect("clear");
        let cleared = fixture.store.get_profile(profile_id(n)).await.expect("get");
        assert_eq!(cleared.parts().params.context_window, None);
    }
}

#[tokio::test]
async fn adding_round_trips_params_and_conflicts_name_their_field() {
    let fixture = Fixture::new().await;
    let write = fixture.write();
    let stored = fixture.store.add_profile(add(1), write).await.expect("add");
    assert_eq!(stored.parts().params, add(1).params);
    assert_eq!(stored.parts().base_url, add(1).base_url);
    assert!(!stored.has_secret());
    assert_eq!(
        fixture.store.get_profile(profile_id(1)).await.expect("get"),
        stored
    );

    let mut same_name = add(2);
    same_name.name = add(1).name;
    let mut same_id = add(3);
    same_id.profile_id = profile_id(1);
    for (command, field) in [(same_name, "name"), (same_id, "profile_id")] {
        assert_eq!(
            kind_of(fixture.store.add_profile(command, fixture.write()).await),
            ErrorKind::Conflict {
                entity: CatalogEntity::Profile,
                field
            }
        );
    }
}

#[tokio::test]
async fn update_checks_revision_clears_the_endpoint_and_reports_name_conflicts() {
    let fixture = Fixture::new().await;
    let first = fixture
        .store
        .add_profile(add(1), fixture.write())
        .await
        .expect("add");
    fixture
        .store
        .add_profile(add(2), fixture.write())
        .await
        .expect("add");
    let updated = fixture
        .store
        .update_profile(update(1, 1), fixture.write())
        .await
        .expect("update");
    assert_eq!(updated.parts().model.as_str(), "newer");
    assert!(updated.parts().base_url.is_none());
    assert!(updated.parts().revision > first.parts().revision);
    assert!(updated.parts().change_seq > first.parts().change_seq);

    assert_eq!(
        kind_of(
            fixture
                .store
                .update_profile(update(1, 1), fixture.write())
                .await
        ),
        ErrorKind::Conflict {
            entity: CatalogEntity::Profile,
            field: "revision"
        }
    );
    let mut taken = update(1, 2);
    taken.name = Some(add(2).name);
    assert_eq!(
        kind_of(fixture.store.update_profile(taken, fixture.write()).await),
        ErrorKind::Conflict {
            entity: CatalogEntity::Profile,
            field: "name"
        }
    );
    assert_eq!(
        kind_of(
            fixture
                .store
                .update_profile(update(9, 1), fixture.write())
                .await
        ),
        ErrorKind::NotFound {
            entity: CatalogEntity::Profile
        }
    );
}

#[tokio::test]
async fn credentials_must_name_their_own_profile() {
    let fixture = Fixture::new().await;
    fixture
        .store
        .add_profile(add(1), fixture.write())
        .await
        .expect("add");
    let mut foreign = credential(1);
    foreign.credential = CredentialRef::for_profile(profile_id(2));
    let invalid = ErrorKind::Invalid {
        field: "credential_ref",
    };
    assert_eq!(
        kind_of(
            fixture
                .store
                .set_profile_credential(foreign, fixture.write())
                .await
        ),
        invalid
    );
    let mut foreign_add = add(2);
    foreign_add.secret = SecretState::Set(CredentialRef::for_profile(profile_id(1)));
    assert_eq!(
        kind_of(
            fixture
                .store
                .add_profile(foreign_add, fixture.write())
                .await
        ),
        invalid
    );

    let with_secret = fixture
        .store
        .set_profile_credential(credential(1), fixture.write())
        .await
        .expect("set");
    assert!(with_secret.has_secret());
    assert_eq!(
        fixture.store.list_credential_refs().await.expect("refs"),
        [CredentialRef::for_profile(profile_id(1))]
    );
}

#[tokio::test]
async fn a_stored_credential_of_another_profile_is_corrupt() {
    let fixture = Fixture::new().await;
    fixture
        .store
        .add_profile(add(1), fixture.write())
        .await
        .expect("add");
    let foreign = CredentialRef::for_profile(profile_id(2));
    let raw = fixture.raw().await;
    let foreign_arg = foreign.as_str();
    sqlx::query!(
        "UPDATE model_profiles SET credential_ref = ?1, secret_state = 'set'",
        foreign_arg
    )
    .execute(raw.pool())
    .await
    .expect("tamper");
    assert!(matches!(
        kind_of(fixture.store.get_profile(profile_id(1)).await),
        ErrorKind::Corrupt {
            entity: CatalogEntity::Profile,
            ..
        }
    ));
}

#[tokio::test]
async fn a_profile_used_by_a_session_default_cannot_be_removed() {
    let fixture = Fixture::new().await;
    fixture
        .store
        .add_profile(add(1), fixture.write())
        .await
        .expect("add");
    let project = fixture.project(1).await;
    let (_, claim) = fixture.creating(project.project_id, 5).await;
    let mut with_default = summary(5, 1, catalog::SessionStatus::Idle);
    with_default.default_profile = Some(profile_id(1));
    fixture
        .store
        .create_session_finish(CreateSessionFinish {
            session_id: session_id(5),
            summary: with_default,
            completion: crate::support::completion(&claim),
        })
        .await
        .expect("finish");
    let head = fixture.head().await;
    assert_eq!(
        kind_of(
            fixture
                .store
                .remove_profile(remove(1), fixture.write())
                .await
        ),
        in_use(1)
    );
    assert_eq!(fixture.head().await, head);
    fixture
        .store
        .get_profile(profile_id(1))
        .await
        .expect("the profile stays");

    let listings = fixture.store.list_profiles(limit(8)).await.expect("list");
    assert_eq!(listings.first().expect("listing").used_by_sessions, 1);
}

#[tokio::test]
async fn master_default_and_title_selections_block_removal() {
    let fixture = Fixture::new().await;
    fixture
        .store
        .add_profile(add(1), fixture.write())
        .await
        .expect("add");
    let selected = fixture
        .store
        .set_master_profiles(MasterProfileSelection {
            default_profile: Some(profile_id(1)),
            title_profile: Some(profile_id(1)),
        })
        .await
        .expect("select");
    assert_eq!(
        selected.parts().defaults.default_profile,
        Some(profile_id(1))
    );
    assert_eq!(selected.parts().title_profile, Some(profile_id(1)));
    assert_eq!(
        kind_of(
            fixture
                .store
                .remove_profile(remove(1), fixture.write())
                .await
        ),
        in_use(2)
    );

    let cleared = fixture
        .store
        .set_master_profiles(MasterProfileSelection {
            default_profile: None,
            title_profile: None,
        })
        .await
        .expect("clear");
    assert_eq!(cleared.parts().defaults.default_profile, None);
    fixture
        .store
        .remove_profile(remove(1), fixture.write())
        .await
        .expect("removable once cleared");
}

#[tokio::test]
async fn selecting_a_missing_profile_is_not_found_and_changes_nothing() {
    let fixture = Fixture::new().await;
    assert_eq!(
        kind_of(
            fixture
                .store
                .set_master_profiles(MasterProfileSelection {
                    default_profile: Some(profile_id(9)),
                    title_profile: None,
                })
                .await
        ),
        ErrorKind::NotFound {
            entity: CatalogEntity::Profile
        }
    );
    assert_eq!(
        fixture.master().await.parts().defaults.default_profile,
        None
    );
}

#[tokio::test]
async fn removal_deletes_metadata_and_writes_a_tombstone() {
    let fixture = Fixture::new().await;
    fixture
        .store
        .add_profile(add(1), fixture.write())
        .await
        .expect("add");
    fixture
        .store
        .set_profile_credential(credential(1), fixture.write())
        .await
        .expect("set");
    let head = fixture.head().await;
    let tombstone = fixture
        .store
        .remove_profile(remove(1), fixture.write())
        .await
        .expect("remove");
    assert_eq!(tombstone.target, TombstoneTarget::Profile(profile_id(1)));
    assert_eq!(tombstone.seq.get(), head + 1);
    let not_found = ErrorKind::NotFound {
        entity: CatalogEntity::Profile,
    };
    assert_eq!(
        kind_of(fixture.store.get_profile(profile_id(1)).await),
        not_found
    );
    assert_eq!(
        kind_of(
            fixture
                .store
                .remove_profile(remove(1), fixture.write())
                .await
        ),
        not_found
    );
    assert!(
        fixture
            .store
            .list_credential_refs()
            .await
            .expect("refs")
            .is_empty()
    );
}

#[tokio::test]
async fn profiles_list_by_name_within_the_limit() {
    let fixture = Fixture::new().await;
    for n in [2, 1] {
        fixture
            .store
            .add_profile(add(n), fixture.write())
            .await
            .expect("add");
    }
    let listed = fixture.store.list_profiles(limit(8)).await.expect("list");
    let names: Vec<_> = listed
        .iter()
        .map(|listing| listing.profile.parts().name.as_str())
        .collect();
    assert_eq!(names, ["profile 1", "profile 2"]);
    assert_eq!(
        fixture
            .store
            .list_profiles(limit(1))
            .await
            .expect("list")
            .len(),
        1
    );
}

#[tokio::test]
async fn a_new_master_defaults_to_doing_the_work_and_allowing_edits_and_commands() {
    let fixture = Fixture::new().await;
    assert_eq!(
        fixture.master().await.parts().defaults,
        SessionDefaults::initial()
    );
    assert_eq!(SessionDefaults::initial().mode, SessionMode::Agent);
}

#[tokio::test]
async fn session_defaults_are_saved_together_and_survive_a_reload() {
    let fixture = Fixture::new().await;
    fixture
        .store
        .add_profile(add(1), fixture.write())
        .await
        .expect("add");
    let defaults = SessionDefaults {
        mode: SessionMode::Plan,
        default_profile: Some(profile_id(1)),
        edit: Permission::Ask,
        run_commands: Permission::Allow,
    };
    let saved = fixture
        .store
        .set_session_defaults(defaults)
        .await
        .expect("save");
    assert_eq!(saved.parts().defaults, defaults);
    assert_eq!(fixture.master().await.parts().defaults, defaults);
}

#[tokio::test]
async fn defaults_naming_a_missing_profile_are_refused_and_change_nothing() {
    let fixture = Fixture::new().await;
    let defaults = SessionDefaults {
        mode: SessionMode::Ask,
        default_profile: Some(profile_id(9)),
        edit: Permission::Ask,
        run_commands: Permission::Ask,
    };
    assert_eq!(
        kind_of(fixture.store.set_session_defaults(defaults).await),
        ErrorKind::NotFound {
            entity: CatalogEntity::Profile
        }
    );
    assert_eq!(
        fixture.master().await.parts().defaults,
        SessionDefaults::initial()
    );
}
