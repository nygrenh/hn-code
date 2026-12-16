//! Profiles: in-use refusal, secret handling, and secrets kept out of Debug and logs.
use crate::prelude::*;

use std::{
    io,
    sync::{Arc, Mutex},
};

use catalog::{PageLimit, Precondition};
use key_store::{KeyAlias, KeyStore};
use tracing_subscriber::fmt::MakeWriter;

use super::fixtures::{
    Env, add_profile, create, device, enqueue, key, profile_command, register, shutdown,
    text_round, wait_for,
};

mod settings;

const SECRET: &str = "sk-test-0123456789-very-secret";

#[tokio::test(flavor = "multi_thread")]
async fn profile_in_use_by_a_session_default_cannot_be_removed() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let profile = add_profile(&runtime, "used", Some(SECRET)).await;
    let profile_id = profile.parts().profile_id;
    create(&runtime, &project, Some(profile_id)).await;
    let error = runtime
        .remove_profile(profile_id, device(), key())
        .await
        .expect_err("in use");
    assert!(matches!(
        error.kind(),
        ErrorKind::Catalog {
            kind: catalog::ErrorKind::PreconditionFailed {
                reason: Precondition::ProfileInUse { count: 1 }
            }
        }
    ));
    let alias = KeyAlias::provider(profile_id.as_bytes());
    env.keys().get_provider_key(&alias).expect("secret kept");
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_an_unused_profile_deletes_its_secret() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let profile = add_profile(&runtime, "unused", Some(SECRET)).await;
    let profile_id = profile.parts().profile_id;
    runtime
        .remove_profile(profile_id, device(), key())
        .await
        .expect("removed");
    let alias = KeyAlias::provider(profile_id.as_bytes());
    let missing = env
        .keys()
        .get_provider_key(&alias)
        .expect_err("secret gone");
    assert_eq!(missing.kind(), key_store::ErrorKind::NotFound);
    let limit = PageLimit::try_from(8_u16).expect("limit");
    assert!(runtime.list_profiles(limit).await.expect("list").is_empty());
    shutdown(runtime).await;
}

/// Collects formatted log lines.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Captured {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Set in the child process that runs [`leak_check`].
const LEAK_CHECK_CHILD: &str = "HN_CODE_LEAK_CHECK_CHILD";

// Its own process: tracing caches callsite interest process-wide, so parallel tests would
// disable callsites under a thread-local subscriber.
#[test]
fn secrets_are_absent_from_debug_and_tracing_output() {
    if std::env::var_os(LEAK_CHECK_CHILD).is_some() {
        return tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(leak_check());
    }
    let (_crate, module) = module_path!().split_once("::").expect("module path");
    let name = format!("{module}::secrets_are_absent_from_debug_and_tracing_output");
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([name.as_str(), "--exact", "--nocapture"])
        .env(LEAK_CHECK_CHILD, "1")
        .output()
        .expect("child test run");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

async fn leak_check() {
    let captured = Captured::default();
    // Global, so blocking-pool threads log here too.
    tracing_subscriber::fmt()
        .with_max_level(tracing_subscriber::filter::LevelFilter::TRACE)
        .with_writer(captured.clone())
        .with_ansi(false)
        .init();
    let env = Env::new(vec![text_round("ok")]);
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let command = profile_command("secret", Some(SECRET));
    let command_debug = format!("{command:?}");
    let profile = runtime
        .add_profile(command, device(), key())
        .await
        .expect("add")
        .value;
    let session = create(&runtime, &project, Some(profile.parts().profile_id)).await;
    let session_id = session.parts().session_id;
    enqueue(&runtime, session_id, "hello").await;
    wait_for("turn finished", || async {
        let entry = runtime.get_session(session_id).await.ok()?;
        (entry.parts().summary.status == catalog::SessionStatus::Idle
            && entry.parts().summary.indexed_through.get() > 2)
            .then_some(())
    })
    .await;
    assert_eq!(
        env.factory.secret_lengths.lock().expect("lock").as_slice(),
        &[SECRET.len()],
        "the provider got the secret"
    );
    let limit = PageLimit::try_from(8_u16).expect("limit");
    let listing = runtime.list_profiles(limit).await.expect("list");
    let alias = KeyAlias::provider(profile.parts().profile_id.as_bytes());
    let stored = env.keys().get_provider_key(&alias).expect("stored");
    let debug = [
        command_debug,
        format!("{profile:?}"),
        format!("{listing:?}"),
        format!("{runtime:?}"),
        format!("{session:?}"),
        format!("{stored:?}"),
    ];
    shutdown(runtime).await;
    for text in debug {
        assert!(
            !text.contains(SECRET),
            "debug output leaks the secret: {text}"
        );
    }
    let logs = String::from_utf8(captured.0.lock().expect("lock").clone()).expect("utf-8");
    assert!(
        logs.contains("master runtime started"),
        "logs were captured"
    );
    assert!(!logs.contains(SECRET), "logs leak the secret");
}
