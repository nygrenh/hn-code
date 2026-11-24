//! Project and profile rules, idempotency replay, and the actor scope.
use tau_catalog::{
    Actor, ActorKey, Archival, BaseUrl, BranchName, CatalogEntity, ChangeSeq, CommandDigest,
    CommandKind, CredentialRef, ErrorKind, IdempotencyClaim, IdempotencyOutcome, IdempotencyRecord,
    IdempotencyRef, IdempotencyState, ModelName, ModelProfile, ModelProfileParts, Precondition,
    ProfileName, ProfileParams, ProfileUsage, Project, ProjectName, ProjectSlug, ProviderKind,
    RepoPath, Revision, SecretState, UnarchiveProject, UpdateProject,
    re_exports::{DeviceId, IdempotencyKey, MasterId, ProfileId, ProjectId, Timestamp},
};

fn at(millis: i64) -> Timestamp {
    Timestamp::from_unix_millis(millis).expect("timestamp")
}

fn project() -> Project {
    Project {
        project_id: ProjectId::from_bytes([1; 16]),
        name: ProjectName::try_from("p").expect("name"),
        slug: ProjectSlug::try_from("p").expect("slug"),
        repo_path: RepoPath::try_from("/repo").expect("path"),
        default_branch: BranchName::try_from("main").expect("branch"),
        created_by: Actor::Master,
        created_at: at(1),
        updated_at: at(1),
        revision: Revision::MIN,
        archived: None,
        change_seq: ChangeSeq::MIN,
    }
}

fn profile_id() -> ProfileId {
    ProfileId::from_bytes([0xcd; 16])
}

fn profile_parts(secret: SecretState) -> ModelProfileParts {
    ModelProfileParts {
        profile_id: profile_id(),
        name: ProfileName::try_from("fast").expect("name"),
        provider_kind: ProviderKind::try_from("openai").expect("kind"),
        model: ModelName::try_from("gpt").expect("model"),
        base_url: Some(BaseUrl::try_from("https://example.test").expect("url")),
        params: ProfileParams::default(),
        secret,
        created_by: Actor::Master,
        created_at: at(1),
        updated_by: Actor::Master,
        updated_at: at(1),
        revision: Revision::MIN,
        change_seq: ChangeSeq::MIN,
    }
}

fn record(state: IdempotencyState) -> IdempotencyRecord {
    IdempotencyRecord {
        claim: IdempotencyClaim {
            reference: IdempotencyRef {
                actor_key: ActorKey::from_bytes([1; 32]),
                key: IdempotencyKey::from_bytes([2; 16]),
            },
            command_kind: kind("create_session"),
            digest: digest(3),
            created_at: at(1),
        },
        state,
    }
}

fn kind(name: &str) -> CommandKind {
    CommandKind::try_from(name).expect("kind")
}

fn digest(byte: u8) -> CommandDigest {
    CommandDigest::from_bytes([byte; 32])
}

fn done() -> IdempotencyState {
    IdempotencyState::Done {
        outcome: IdempotencyOutcome::try_from(vec![1, 2, 3]).expect("outcome"),
        completed_at: at(2),
    }
}

#[test]
fn archived_project_refuses_new_sessions() {
    project().ensure_open().expect("open project");
    let archived = Project {
        archived: Some(Archival {
            at: at(2),
            by: Actor::Master,
        }),
        ..project()
    };
    assert_eq!(
        archived.ensure_open().expect_err("archived").kind(),
        ErrorKind::PreconditionFailed {
            reason: Precondition::ProjectArchived
        }
    );
}

#[test]
fn project_with_non_archived_sessions_cannot_be_archived() {
    project().ensure_archivable(0).expect("all archived");
    assert_eq!(
        project()
            .ensure_archivable(3)
            .expect_err("sessions remain")
            .kind(),
        ErrorKind::PreconditionFailed {
            reason: Precondition::ActiveSessions { count: 3 }
        }
    );
}

#[test]
fn stale_project_revision_conflicts() {
    project().ensure_revision(Revision::MIN).expect("current");
    assert_eq!(
        project()
            .ensure_revision(Revision::MIN.next().expect("next"))
            .expect_err("stale")
            .kind(),
        ErrorKind::Conflict {
            entity: CatalogEntity::Project,
            field: "revision"
        }
    );
}

fn rename(name: Option<&str>, branch: Option<&str>) -> UpdateProject {
    UpdateProject {
        project_id: project().project_id,
        expected_revision: Revision::MIN,
        name: name.map(|name| ProjectName::try_from(name).expect("name")),
        default_branch: branch.map(|branch| BranchName::try_from(branch).expect("branch")),
        at: at(5),
    }
}

#[test]
fn project_update_applies_changes_and_bumps_the_revision() {
    let mut updated = project();
    updated
        .apply_update(rename(Some("q"), None))
        .expect("rename");
    assert_eq!(updated.name.as_str(), "q");
    assert_eq!(updated.default_branch.as_str(), "main");
    assert_eq!(updated.revision, Revision::MIN.next().expect("next"));
    assert_eq!(updated.updated_at, at(5));
    assert_eq!(updated.slug, project().slug, "the slug is immutable");
}

#[test]
fn empty_project_update_is_invalid_and_changes_nothing() {
    let mut unchanged = project();
    assert_eq!(
        unchanged
            .apply_update(rename(None, None))
            .expect_err("empty")
            .kind(),
        ErrorKind::Invalid { field: "update" }
    );
    assert_eq!(unchanged, project());
}

#[test]
fn archived_project_refuses_updates() {
    let archived = Project {
        archived: Some(Archival {
            at: at(2),
            by: Actor::Master,
        }),
        ..project()
    };
    let mut target = archived.clone();
    assert_eq!(
        target
            .apply_update(rename(Some("q"), Some("trunk")))
            .expect_err("archived")
            .kind(),
        ErrorKind::PreconditionFailed {
            reason: Precondition::ProjectArchived
        }
    );
    assert_eq!(target, archived);
}

#[test]
fn stale_project_update_conflicts_on_revision() {
    let mut target = project();
    let mut stale = rename(Some("q"), None);
    stale.expected_revision = Revision::MIN.next().expect("next");
    assert_eq!(
        target.apply_update(stale).expect_err("stale").kind(),
        ErrorKind::Conflict {
            entity: CatalogEntity::Project,
            field: "revision"
        }
    );
    assert_eq!(target, project());
}

fn archived() -> Project {
    Project {
        archived: Some(Archival {
            at: at(2),
            by: Actor::Master,
        }),
        revision: Revision::MIN.next().expect("next"),
        ..project()
    }
}

fn unarchive(expected_revision: Revision) -> UnarchiveProject {
    UnarchiveProject {
        project_id: project().project_id,
        expected_revision,
        at: at(7),
    }
}

#[test]
fn unarchiving_clears_the_archival_and_bumps_the_revision() {
    let mut target = archived();
    target
        .apply_unarchive(unarchive(archived().revision))
        .expect("unarchive");
    assert_eq!(target.archived, None);
    assert_eq!(target.revision, archived().revision.next().expect("next"));
    assert_eq!(target.updated_at, at(7));
    target.ensure_open().expect("open again");
}

#[test]
fn unarchiving_an_open_project_is_a_precondition_failure() {
    let mut target = project();
    assert_eq!(
        target
            .apply_unarchive(unarchive(Revision::MIN))
            .expect_err("open")
            .kind(),
        ErrorKind::PreconditionFailed {
            reason: Precondition::ProjectOpen {
                current: Revision::MIN
            }
        }
    );
    assert_eq!(target, project());
}

#[test]
fn stale_unarchive_conflicts_on_revision() {
    let mut target = archived();
    assert_eq!(
        target
            .apply_unarchive(unarchive(Revision::MIN))
            .expect_err("stale")
            .kind(),
        ErrorKind::Conflict {
            entity: CatalogEntity::Project,
            field: "revision"
        }
    );
    assert_eq!(target, archived());
}

#[test]
fn profile_referenced_by_anything_cannot_be_removed() {
    ProfileUsage::default().ensure_removable().expect("unused");
    let cases = [
        (
            ProfileUsage {
                session_defaults: 2,
                ..ProfileUsage::default()
            },
            2,
        ),
        (
            ProfileUsage {
                is_master_default: true,
                ..ProfileUsage::default()
            },
            1,
        ),
        (
            ProfileUsage {
                is_title_profile: true,
                ..ProfileUsage::default()
            },
            1,
        ),
        (
            ProfileUsage {
                session_defaults: 2,
                is_master_default: true,
                is_title_profile: true,
            },
            4,
        ),
    ];
    for (usage, count) in cases {
        assert_eq!(
            usage.ensure_removable().expect_err("in use").kind(),
            ErrorKind::PreconditionFailed {
                reason: Precondition::ProfileInUse { count }
            }
        );
    }
}

#[test]
fn profile_credential_naming_another_profile_is_corrupt() {
    let foreign = CredentialRef::for_profile(ProfileId::from_bytes([1; 16]));
    let error = ModelProfile::from_parts(profile_parts(SecretState::Set(foreign)))
        .expect_err("foreign credential");
    assert!(matches!(
        error.kind(),
        ErrorKind::Corrupt {
            entity: CatalogEntity::Profile,
            ..
        }
    ));
}

#[test]
fn profile_reports_whether_a_secret_exists_without_holding_one() {
    let without = ModelProfile::from_parts(profile_parts(SecretState::None)).expect("profile");
    assert!(!without.has_secret());

    let own = CredentialRef::for_profile(profile_id());
    let with =
        ModelProfile::from_parts(profile_parts(SecretState::Set(own.clone()))).expect("profile");
    assert!(with.has_secret());
    let output = format!("{with:?}");
    assert!(
        output.contains(own.as_str()),
        "only the alias appears: {output}"
    );
}

#[test]
fn stale_profile_revision_conflicts() {
    let profile = ModelProfile::from_parts(profile_parts(SecretState::None)).expect("profile");
    assert_eq!(
        profile
            .ensure_revision(Revision::MIN.next().expect("next"))
            .expect_err("stale")
            .kind(),
        ErrorKind::Conflict {
            entity: CatalogEntity::Profile,
            field: "revision"
        }
    );
}

#[test]
fn same_key_same_command_replays_the_stored_outcome() {
    let record = record(done());
    let outcome = record
        .replay(&kind("create_session"), &digest(3))
        .expect("replay");
    assert_eq!(outcome.as_bytes(), [1, 2, 3]);
}

#[test]
fn same_key_different_digest_or_kind_is_an_idempotency_conflict() {
    let record = record(done());
    assert_eq!(
        record
            .replay(&kind("create_session"), &digest(4))
            .expect_err("digest differs")
            .kind(),
        ErrorKind::IdempotencyConflict
    );
    assert_eq!(
        record
            .replay(&kind("delete_session"), &digest(3))
            .expect_err("kind differs")
            .kind(),
        ErrorKind::IdempotencyConflict
    );
}

#[test]
fn retry_of_a_pending_command_is_busy_and_conflict_outranks_it() {
    let pending = record(IdempotencyState::Pending);
    assert_eq!(
        pending
            .replay(&kind("create_session"), &digest(3))
            .expect_err("pending")
            .kind(),
        ErrorKind::Busy
    );
    assert_eq!(
        pending
            .replay(&kind("create_session"), &digest(4))
            .expect_err("different command")
            .kind(),
        ErrorKind::IdempotencyConflict
    );
}

#[test]
fn idempotency_outcome_debug_prints_only_its_length() {
    let outcome = IdempotencyOutcome::try_from(vec![0xab; 3]).expect("outcome");
    assert_eq!(format!("{outcome:?}"), "IdempotencyOutcome(3 bytes)");
}

#[test]
fn actor_key_is_the_device_id_or_the_master_id() {
    let master = MasterId::from_static_pub(&[1; 32]);
    let device = DeviceId::from_static_pub(&[1; 32]);
    assert_eq!(
        ActorKey::of(Actor::Master, master).as_bytes(),
        master.as_bytes()
    );
    assert_eq!(
        ActorKey::of(Actor::Device(device), master).as_bytes(),
        device.as_bytes()
    );
    assert_ne!(
        ActorKey::of(Actor::Master, master),
        ActorKey::of(Actor::Device(device), master),
        "one key under two roles never collides"
    );
}
