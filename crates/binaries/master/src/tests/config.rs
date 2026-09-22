#![allow(
    unused_imports,
    reason = "these config tests only exercise the provider config module, not master's prelude"
)]
use crate::prelude::*;

use super::*;

#[test]
fn configured_openrouter_uses_the_canonical_endpoint() {
    let config = openai_config(
        ConfiguredProviderKind::OpenRouter,
        "test-key".to_owned(),
        "openai/gpt-4o-mini".to_owned(),
        None,
    )
    .expect("OpenRouter test configuration should be valid");
    assert_eq!(config.base_url(), "https://openrouter.ai/api");
}
#[test]
fn model_profile_aliases_reject_untrusted_wire_input() {
    validate_profile_alias("openrouter-main").expect("safe profile alias should be accepted");
    assert!(validate_profile_alias("OpenRouter").is_err());
    assert!(validate_profile_alias("../../secret").is_err());
    assert!(validate_profile_alias("").is_err());
}
#[test]
fn model_profile_configuration_rejects_unknown_fields() {
    let configuration = r#"
default_profile = "openai-main"

[profiles.openai-main]
provider = "openai-compatible"
model = "gpt-5"
api_key_env = "TEST_API_KEY"
base-url = "https://provider.example"
"#;
    toml::from_str::<ModelConfigFile>(configuration)
        .expect_err("unknown model profile configuration fields should be rejected");
}
#[test]
fn openrouter_profiles_load_from_a_separate_credentials_file() {
    let fixture = ModelConfigFixture::new();
    let config = fixture.file("models.toml");
    let credentials = fixture.file("credentials.toml");
    std::fs::write(&config, "default_profile = \"\"\n[profiles]\n")
        .expect("configuration fixture should write");
    let registry = add_openrouter_model_profile(
        config.clone(),
        credentials.clone(),
        "router".to_owned(),
        "openai/gpt-4.1".to_owned(),
        "sk-or-v1-test-secret".to_owned(),
    )
    .expect("OpenRouter profile should persist and initialize");
    assert!(registry.contains("router"));
    let config_text = std::fs::read_to_string(&config).expect("configuration should be readable");
    assert!(config_text.contains("credential = \"router\""));
    assert!(!config_text.contains("sk-or-v1-test-secret"));
    let credential_text =
        std::fs::read_to_string(&credentials).expect("credentials should be readable");
    assert!(credential_text.contains("sk-or-v1-test-secret"));
    let reloaded = model_profile_registry_from_file(config, Some(credentials))
        .expect("credentials-backed profile should reload");
    assert!(reloaded.contains("router"));
}
#[test]
fn interrupted_model_profile_transaction_recovers_both_files() {
    let _test_lock = MODEL_PROFILE_MUTATION_TEST_LOCK
        .lock()
        .expect("model profile mutation test lock should be available");
    let fixture = ModelConfigFixture::new();
    let config = fixture.file("models.toml");
    let credentials = fixture.file("credentials.toml");
    std::fs::write(&config, "default_profile = \"\"\n[profiles]\n")
        .expect("configuration fixture should write");
    FAIL_MODEL_PROFILE_CONFIG_APPLY.store(true, Ordering::SeqCst);
    let result = add_openrouter_model_profile(
        config.clone(),
        credentials.clone(),
        "router".to_owned(),
        "openai/gpt-4.1".to_owned(),
        "sk-or-v1-test-secret".to_owned(),
    );
    let Err(error) = result else {
        panic!("injected second target failure should interrupt the transaction");
    };
    assert!(!error.message().contains("sk-or-v1-test-secret"));
    assert!(model_profile_journal_path(&config).exists());

    let recovered = model_profile_registry_from_file(config.clone(), Some(credentials))
        .expect("startup recovery should replay the intended transaction");
    assert!(recovered.contains("router"));
    assert!(!model_profile_journal_path(&config).exists());
}
#[::tokio::test]
async fn completed_profile_selection_clears_matching_stale_intent() {
    let fixture = ModelConfigFixture::new();
    let config = fixture.file("models.toml");
    let session_id = id_base::Id::new_v4().unwrap();
    let request_id = id_base::Id::new_v4().unwrap();
    let identity = id_base::CommandIdentity::from_bytes([11; 32]);
    begin_model_profile_selection_intent(&config, session_id, request_id, identity, "router")
        .unwrap();

    let owner = MasterTaskOwner::new();
    assert!(
        clear_completed_profile_selection_intent(
            &owner,
            &config,
            session_id,
            request_id,
            identity,
            "router",
            SessionStatus::Completed,
        )
        .await
        .unwrap()
    );
    assert!(!model_profile_selection_intent_path(&config).exists());

    begin_model_profile_selection_intent(
        &config,
        session_id,
        id_base::Id::new_v4().unwrap(),
        id_base::CommandIdentity::from_bytes([12; 32]),
        "later",
    )
    .expect("a terminal stale intent must not block a later add");
}
#[test]
fn concurrent_adds_preserve_both_profiles() {
    let _test_lock = MODEL_PROFILE_MUTATION_TEST_LOCK
        .lock()
        .expect("model profile mutation test lock should be available");
    let fixture = ModelConfigFixture::new();
    let config = fixture.file("models.toml");
    let credentials = fixture.file("credentials.toml");
    std::fs::write(&config, "default_profile = \"\"\n[profiles]\n")
        .expect("configuration fixture should write");
    std::thread::scope(|scope| {
        for alias in ["router-a", "router-b"] {
            let config = config.clone();
            let credentials = credentials.clone();
            scope.spawn(move || {
                add_openrouter_model_profile(
                    config,
                    credentials,
                    alias.to_owned(),
                    "openai/gpt-4.1".to_owned(),
                    "sk-or-v1-test-secret".to_owned(),
                )
                .expect("concurrent profile add should succeed");
            });
        }
    });
    let registry = model_profile_registry_from_file(config, Some(credentials))
        .expect("concurrently updated configuration should load");
    assert!(registry.contains("router-a"));
    assert!(registry.contains("router-b"));
}
#[test]
fn profile_selection_intent_retries_without_readding_configuration() {
    let fixture = ModelConfigFixture::new();
    let config = fixture.file("models.toml");
    let credentials = fixture.file("credentials.toml");
    std::fs::write(&config, "default_profile = \"\"\n[profiles]\n")
        .expect("configuration fixture should write");
    let session_id = id_base::Id::new_v4().expect("fixture session id should exist");
    let request_id = id_base::Id::new_v4().expect("fixture request id should exist");
    let identity = id_base::CommandIdentity::from_bytes([7; 32]);
    let first = prepare_openrouter_model_profile_selection(
        ProfileSelectionRequest {
            config_path: config.clone(),
            credentials_path: credentials.clone(),
            session_id,
            request_id,
            command_identity: identity,
            alias: "router".to_owned(),
        },
        "openai/gpt-4.1".to_owned(),
        "sk-or-v1-test-secret".to_owned(),
    )
    .expect("initial profile configuration should succeed");
    assert!(first.contains("router"));
    assert!(model_profile_selection_intent_path(&config).exists());

    let retry = prepare_openrouter_model_profile_selection(
        ProfileSelectionRequest {
            config_path: config.clone(),
            credentials_path: credentials.clone(),
            session_id,
            request_id,
            command_identity: identity,
            alias: "router".to_owned(),
        },
        "openai/gpt-4.1".to_owned(),
        "sk-or-v1-test-secret".to_owned(),
    )
    .expect("matching retry should reuse the committed profile");
    assert!(retry.contains("router"));
    let conflict = begin_model_profile_selection_intent(
        &config,
        session_id,
        id_base::Id::new_v4().expect("fixture request id should exist"),
        identity,
        "router",
    )
    .expect_err("another request must not claim the pending selection");
    assert_eq!(conflict.kind(), ErrorKind::Resource);

    clear_model_profile_selection_intent(&config, session_id, request_id, identity, "router")
        .expect("durable selection should finalize its intent");
    assert!(!model_profile_selection_intent_path(&config).exists());
}
#[test]
fn atomic_write_ignores_stale_pid_named_temporary_files() {
    let fixture = ModelConfigFixture::new();
    let path = fixture.file("models.toml");
    let stale = fixture
        .path
        .join(format!(".models.toml.{}.tmp", std::process::id()));
    std::fs::write(&stale, "stale").expect("stale fixture temporary should write");
    atomic_write(&path, b"configured", false)
        .expect("unique temporary names must not collide with stale PID names");
    assert_eq!(std::fs::read(&path).unwrap(), b"configured");
    assert!(stale.exists());
}
#[test]
fn atomic_write_temporary_guard_removes_only_its_owned_file() {
    let fixture = ModelConfigFixture::new();
    let temporary = fixture.file("owned.tmp");
    std::fs::write(&temporary, "temporary").expect("temporary fixture should write");
    {
        let _cleanup = AtomicWriteTemporary::new(temporary.clone());
    }
    assert!(!temporary.exists());
}
#[test]
fn advisory_profile_lock_is_reusable_without_unlinking_its_path() {
    let fixture = ModelConfigFixture::new();
    let config = fixture.file("models.toml");
    with_model_profile_lock(&config, || Ok(())).expect("first lock should acquire");
    assert!(model_profile_lock_path(&config).exists());
    with_model_profile_lock(&config, || Ok(())).expect("released advisory lock should reacquire");
}
#[test]
fn advisory_profile_lock_is_released_after_a_crashed_subprocess() {
    let fixture = ModelConfigFixture::new();
    let config = fixture.file("models.toml");
    let status = std::process::Command::new(
        std::env::current_exe().expect("test binary path should be available"),
    )
    .args([
        "--exact",
        "tests::config::profile_lock_crash_helper",
        "--ignored",
    ])
    .env("TAU_TEST_MODEL_PROFILE_LOCK", config.as_os_str())
    .status()
    .expect("crash helper should start");
    assert!(!status.success(), "helper must terminate abruptly");
    with_model_profile_lock(&config, || Ok(()))
        .expect("operating system must release an exited process lock");
}
#[test]
#[ignore = "invoked by advisory_profile_lock_is_released_after_a_crashed_subprocess"]
fn profile_lock_crash_helper() {
    let config = std::env::var_os("TAU_TEST_MODEL_PROFILE_LOCK")
        .map(PathBuf::from)
        .expect("parent must provide the model profile lock path");
    let _result: Result<(), Error> = with_model_profile_lock(&config, || std::process::abort());
}
#[cfg(unix)]
#[test]
fn credentials_file_requires_exact_private_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = ModelConfigFixture::new();
    let credentials = fixture.file("credentials.toml");
    std::fs::write(&credentials, "[credentials]\n").expect("credentials fixture should write");
    std::fs::set_permissions(&credentials, std::fs::Permissions::from_mode(0o640))
        .expect("fixture permissions should update");
    let error = read_model_credentials(&credentials)
        .expect_err("group-readable credentials should be rejected");
    assert_eq!(error.kind(), ErrorKind::Startup);
    atomic_write(&credentials, b"[credentials]\n", true)
        .expect("private credential replacement should succeed");
    read_model_credentials(&credentials).expect("0600 credentials should load");
}
#[test]
fn unknown_or_invalid_credentials_fail_without_exposing_the_secret() {
    let fixture = ModelConfigFixture::new();
    let config = fixture.file("models.toml");
    let credentials = fixture.file("credentials.toml");
    std::fs::write(&config, "default_profile = \"router\"\n[profiles.router]\nprovider = \"openrouter\"\nmodel = \"openai/gpt-4.1\"\ncredential = \"missing\"\n")
            .expect("configuration fixture should write");
    atomic_write(
        &credentials,
        b"[credentials.other]\napi_key = \"sk-or-v1-test-secret\"\n",
        true,
    )
    .expect("credentials fixture should write");
    let Err(error) = model_profile_registry_from_file(config.clone(), Some(credentials.clone()))
    else {
        panic!("unknown credential should fail");
    };
    assert!(!error.message().contains("sk-or-v1-test-secret"));
    atomic_write(
        &credentials,
        b"credentials = [\"sk-or-v1-test-secret\"]\n",
        true,
    )
    .expect("invalid credentials fixture should write");
    let Err(error) = model_profile_registry_from_file(config, Some(credentials)) else {
        panic!("invalid credential file should fail");
    };
    assert!(!error.message().contains("sk-or-v1-test-secret"));
}
#[test]
fn atomic_write_uses_current_directory_for_a_bare_filename() {
    let _current_directory = CURRENT_DIRECTORY_LOCK
        .lock()
        .expect("current directory lock should be available");
    let fixture = ModelConfigFixture::new();
    let _directory = CurrentDirectoryGuard::enter(&fixture.path);
    atomic_write(Path::new("models.toml"), b"configured", false)
        .expect("bare filename should atomically write in the current directory");
    assert_eq!(
        std::fs::read_to_string("models.toml").expect("bare filename should be readable"),
        "configured"
    );
}
#[test]
fn implicit_profile_is_the_legacy_default() {
    let provider = model_provider(
        OpenAiConfig::try_new("test-key", "gpt-4o-mini", Duration::from_secs(30))
            .expect("test configuration should be valid"),
    )
    .expect("test provider should initialize");
    let registry = ModelProfileRegistry::implicit(provider);
    assert_eq!(registry.default_profile, "default");
    assert!(registry.provider("default").is_some());
    assert_eq!(
        registry
            .wire_profiles(Some("default"))
            .first()
            .expect("implicit registry should contain its default profile")
            .alias,
        "default"
    );
}
#[test]
fn empty_registry_has_no_default_provider() {
    let registry = ModelProfileRegistry::empty();
    assert!(registry.default_provider().is_err());
    assert!(registry.default_provider().ok().is_none());
    assert!(!registry.contains("default"));
}
#[test]
fn openai_provider_from_values_is_none_when_unset() {
    let provider = openai_provider_from_values(None, None, None)
        .expect("unset provider config should not be fatal");
    assert!(provider.is_none());
}
#[test]
fn openai_provider_from_values_fails_loud_when_key_set_but_model_missing() {
    let Err(error) = openai_provider_from_values(Some("test-key".to_owned()), None, None) else {
        panic!("a set but incomplete provider config should fail");
    };
    assert_eq!(error.kind(), ErrorKind::Startup);
}
#[cfg(target_os = "linux")]
#[test]
fn linux_defaults_to_private_filesystem_credentials() {
    assert_eq!(
        resolve_credential_store(credential_settings(None, None)).unwrap(),
        ResolvedCredentialStore::Filesystem(PathBuf::from(DEFAULT_FILE_KEY_STORE_PATH))
    );
}
#[test]
fn legacy_key_store_path_explicitly_selects_filesystem_credentials() {
    assert_eq!(
        resolve_credential_store(credential_settings(None, Some("private/credentials"))).unwrap(),
        ResolvedCredentialStore::Filesystem(PathBuf::from("private/credentials"))
    );
}
#[test]
fn filesystem_backend_uses_its_default_or_configured_path() {
    assert_eq!(
        resolve_credential_store(credential_settings(Some("filesystem"), None)).unwrap(),
        ResolvedCredentialStore::Filesystem(PathBuf::from(DEFAULT_FILE_KEY_STORE_PATH))
    );
    assert_eq!(
        resolve_credential_store(credential_settings(
            Some("filesystem"),
            Some("private/credentials"),
        ))
        .unwrap(),
        ResolvedCredentialStore::Filesystem(PathBuf::from("private/credentials"))
    );
}
#[test]
fn native_backend_rejects_a_filesystem_path() {
    let error = resolve_credential_store(credential_settings(
        Some("native"),
        Some("private/credentials"),
    ))
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Startup);
}
#[test]
fn credential_backend_rejects_invalid_or_empty_settings() {
    let backend_error =
        resolve_credential_store(credential_settings(Some("automatic"), None)).unwrap_err();
    assert_eq!(backend_error.kind(), ErrorKind::Startup);

    let path_error =
        resolve_credential_store(credential_settings(Some("filesystem"), Some(""))).unwrap_err();
    assert_eq!(path_error.kind(), ErrorKind::Startup);
}
#[cfg(target_os = "linux")]
#[test]
fn explicit_native_credentials_are_unavailable_without_fallback_on_linux() {
    let resolved = resolve_credential_store(credential_settings(Some("native"), None)).unwrap();
    assert_eq!(resolved, ResolvedCredentialStore::Native);

    let error = OsKeyStore::new().unwrap_err();
    assert_eq!(error.kind(), key_store::ErrorKind::Unavailable);
    let master_error = key_store_error("native credential store is unavailable", error);
    assert_eq!(master_error.kind(), ErrorKind::Unavailable);
}
