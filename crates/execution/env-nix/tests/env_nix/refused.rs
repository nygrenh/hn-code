//! Sources and answers of Nix that are refused. Real Nix does not run.
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use hn_code_env_nix::{Control, ErrorKind, Freshness, re_exports::CancellationToken};

use crate::fixture::{World, capture, control, inspect, runs, until};

const FLAKE: &str = "{ outputs = _: { }; }";

fn lock(locked: &str) -> String {
    format!(
        r#"{{"nodes":{{"dep":{{"locked":{locked}}},"root":{{"inputs":{{"dep":"dep"}}}}}},"root":"root","version":7}}"#
    )
}

/// Prints `variables` as a dev shell; everything before that succeeds.
fn printing(variables: &str) -> String {
    format!(
        "case \"$*\" in\n*'store add'*) echo /nix/store/0pyz2yqh3dicxn8sgiqgbvp052rxm42h-source;;\n\
         *print-dev-env*) echo '{{\"variables\":{variables}}}';;\nesac"
    )
}

#[tokio::test]
async fn uncommitted_inputs_are_refused_and_other_files_do_not_matter() {
    let world = World::new(None);
    let environments = world.open().await;
    let request = world.request(&["nix"]);
    let error = inspect(&environments, &request).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnpinnedSource, "no commit");
    world.write("flake.nix", FLAKE);
    world.write("nix/shell.nix", "1");
    world.write("src/main.rs", "a");
    world.commit();
    let snapshot = inspect(&environments, &request).await.unwrap();
    let files: Vec<_> = snapshot.files().collect();
    assert_eq!(files, ["flake.nix", "nix/shell.nix"]);
    world.write("src/main.rs", "b");
    world.write("notes.txt", "new");
    inspect(&environments, &request).await.unwrap();
    // The size stays, so only the contents tell.
    world.write("nix/shell.nix", "2");
    let error = inspect(&environments, &request).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::DirtySource);
    assert!(error.to_string().contains("nix/shell.nix"), "{error}");
    world.write("nix/shell.nix", "1");
    world.write("nix/more.nix", "1");
    let error = inspect(&environments, &request).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::DirtySource);
    let missing = world.request(&["absent"]);
    let error = inspect(&environments, &missing).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnpinnedSource);
}

#[tokio::test]
async fn a_changed_root_or_import_is_found_while_the_lock_stays_the_same() {
    let world = World::new(None);
    let environments = world.open().await;
    let request = world.request(&["nix"]);
    world.write("flake.nix", FLAKE);
    world.write("flake.lock", &lock(r#"{"type":"path","path":"./nix"}"#));
    world.write("nix/shell.nix", "1");
    world.commit();
    let source = inspect(&environments, &request).await.unwrap().identity();
    let probe = async || environments.probe(&request, source, &control()).await;
    world.write("src/main.rs", "a");
    world.commit();
    assert_eq!(probe().await.unwrap(), Freshness::Unchanged, "other commit");
    for (path, text) in [
        ("flake.nix", "{ outputs = _: { a = 1; }; }"),
        ("nix/shell.nix", "2"),
    ] {
        world.write(path, text);
        assert!(
            matches!(probe().await.unwrap(), Freshness::Changed { reason } if reason.contains(path))
        );
        world.commit();
        assert!(matches!(probe().await.unwrap(), Freshness::Changed { .. }));
        world.git(&["revert", "--no-edit", "HEAD"]);
        assert_eq!(probe().await.unwrap(), Freshness::Unchanged);
    }
    std::fs::remove_file(world.root().join("nix/shell.nix")).unwrap();
    assert!(matches!(probe().await.unwrap(), Freshness::Changed { .. }));
    std::fs::rename(world.root().join(".git"), world.root().join("gone")).unwrap();
    let error = probe().await.unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::UnpinnedSource,
        "unknown is no answer"
    );
}

#[tokio::test]
async fn links_submodules_and_unpinned_flake_inputs_are_refused() {
    let world = World::new(None);
    let environments = world.open().await;
    world.write("flake.nix", FLAKE);
    std::os::unix::fs::symlink("/etc/hostname", world.root().join("link")).unwrap();
    world.commit();
    let error = inspect(&environments, &world.request(&["link"]))
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnpinnedSource);
    let itself = world.root().join(".git");
    world.git(&["submodule", "add", "-q", itself.to_str().unwrap(), "sub"]);
    world.commit();
    let error = inspect(&environments, &world.request(&["sub"]))
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnpinnedSource);

    let request = world.request(&[]);
    let hash = r#""narHash":"sha256-eR71hQBJxi51xQXqDQlE9jFPqQPpo1XE1Avd94GIYJc=""#;
    let rev = r#""rev":"ff0092a3c2dffec3fd30891aba7fec8faddd677d""#;
    let refused = [
        format!(r#"{{"type":"path","path":"/home/me/dep",{hash}}}"#),
        r#"{"type":"path","path":"../dep"}"#.to_owned(),
        format!(r#"{{"type":"git","url":"file:///home/me/dep",{hash},{rev}}}"#),
        format!(r#"{{"type":"git","url":"https://example.org/dep",{hash}}}"#),
        format!(r#"{{"type":"github","owner":"a","repo":"b",{rev}}}"#),
        format!(r#"{{"type":"tarball","url":"file:///dep.tar",{hash}}}"#),
        r#"{"type":"tarball","url":"https://example.org/dep.tar"}"#.to_owned(),
        r#"{"type":"indirect","id":"nixpkgs"}"#.to_owned(),
        "null".to_owned(),
    ];
    for locked in refused {
        world.write("flake.lock", &lock(&locked));
        world.commit();
        let error = inspect(&environments, &request).await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnpinnedSource, "{locked}");
        assert!(error.to_string().contains("`dep`"), "{error}");
    }
    for locked in [
        format!(r#"{{"type":"github","owner":"a","repo":"b",{hash},{rev}}}"#),
        format!(r#"{{"type":"git","url":"https://example.org/dep",{hash},{rev}}}"#),
        format!(r#"{{"type":"tarball","url":"https://example.org/dep.tar",{hash}}}"#),
    ] {
        world.write("flake.lock", &lock(&locked));
        world.commit();
        inspect(&environments, &request).await.unwrap();
    }
}

#[tokio::test]
async fn missing_and_unknown_nix_are_told_apart() {
    let mut world = World::new(None);
    world.write("flake.nix", FLAKE);
    world.commit();
    let request = world.request(&[]);
    let error = capture(&world.open().await, &request).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unavailable);
    world.nix = Some(PathBuf::from("/nonexistent/nix"));
    let error = capture(&world.open().await, &request).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unavailable);
    // `true` answers nothing, as no Nix does.
    world.nix = Some(PathBuf::from("/bin/true"));
    let error = capture(&world.open().await, &request).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnsupportedVersion);
}

#[tokio::test]
async fn unusable_answers_keep_nothing_and_show_no_values() {
    let token = "ghp_0123456789abcdef";
    let big = "x".repeat(70_000);
    let cases = [
        (
            printing(&format!(
                r#"{{"PATH":{{"type":"exported","value":"/a"}},"CC":{{"type":"exported","value":"{token}"}}}}"#
            )),
            ErrorKind::Secret,
        ),
        (
            printing(&format!(
                r#"{{"PATH":{{"type":"exported","value":"/{big}"}}}}"#
            )),
            ErrorKind::TooLarge,
        ),
        (
            "case \"$*\" in *'store add'*) yes;; esac".to_owned(),
            ErrorKind::TooLarge,
        ),
        (
            format!("echo 'error: bad {token}' >&2; exit 1"),
            ErrorKind::Evaluation,
        ),
        (
            "echo 'error: cannot connect to socket at /x' >&2; exit 1".to_owned(),
            ErrorKind::Unavailable,
        ),
        ("echo /etc".to_owned(), ErrorKind::InvalidOutput),
    ];
    for (script, kind) in cases {
        let world = World::with_script(&script);
        world.write("flake.nix", FLAKE);
        world.commit();
        let environments = world.open().await;
        let error = capture(&environments, &world.request(&[]))
            .await
            .unwrap_err();
        assert_eq!(error.kind(), kind, "{error}");
        assert!(!format!("{error:?} {error}").contains(token), "{error:?}");
        assert!(world.kept().is_empty() && environments.identities().is_empty());
    }
}

#[tokio::test]
async fn deadline_and_cancellation_end_the_process_tree() {
    for cancelled in [false, true] {
        let world = World::with_script("echo $$ > \"$HOME/pid\"; sleep 600 & wait");
        world.write("flake.nix", FLAKE);
        world.commit();
        let environments = world.open().await;
        let request = world.request(&[]);
        let snapshot = inspect(&environments, &request).await.unwrap();
        let token = CancellationToken::new();
        let patience = if cancelled { 60 } else { 1 };
        let control = Control::new(
            token.clone(),
            Instant::now() + Duration::from_secs(patience),
        );
        let pid = world.dir.path().join("environments/home/pid");
        let stop = async {
            until("the start", || pid.exists()).await;
            if cancelled {
                token.cancel();
            }
        };
        let (error, ()) = tokio::join!(environments.capture(&request, snapshot, &control), stop);
        let expected = if cancelled {
            ErrorKind::Cancelled
        } else {
            ErrorKind::TimedOut
        };
        assert_eq!(error.unwrap_err().kind(), expected);
        assert!(!runs(&pid));
        assert!(world.kept().is_empty());
    }
}

#[tokio::test]
async fn a_dropped_capture_is_confirmed_by_the_reaper() {
    let world = World::with_script("echo $$ > \"$HOME/pid\"; sleep 600 & wait");
    world.write("flake.nix", FLAKE);
    world.commit();
    let environments = world.open().await;
    let request = world.request(&[]);
    let snapshot = inspect(&environments, &request).await.unwrap();
    let closed = Arc::new(AtomicBool::new(false));
    let told = Arc::clone(&closed);
    let control = control().with_closed_notice(Arc::new(move || {
        told.store(true, Ordering::SeqCst);
        true
    }));
    let pid = world.dir.path().join("environments/home/pid");
    tokio::select! {
        done = environments.capture(&request, snapshot, &control) => panic!("{done:?}"),
        () = until("the start", || pid.exists()) => {}
    }
    until("the notice", || closed.load(Ordering::SeqCst)).await;
    assert!(!runs(&pid));
}

#[tokio::test]
async fn the_port_binds_a_capture_to_the_inspected_source_and_names_each_problem() {
    use exec::{EnvironmentControl, EnvironmentProblem as P, EnvironmentSpec, EnvironmentStore};

    let world = World::new(None);
    let environments = world.open().await;
    let store: &dyn EnvironmentStore = &environments;
    let bounds = || EnvironmentControl {
        cancellation: CancellationToken::new(),
        deadline: Instant::now() + Duration::from_secs(60),
    };
    let problem = |error: exec::Error| match error.kind() {
        exec::ErrorKind::Environment { problem } => problem,
        other => panic!("{other:?}"),
    };
    let spec = EnvironmentSpec {
        root: world.root(),
        shell: "default".to_owned(),
        inputs: vec!["nix".to_owned()],
    };
    world.write("flake.nix", FLAKE);
    world.write("nix/shell.nix", "1");
    world.commit();
    let report = store.inspect(&spec, bounds()).await.unwrap();
    assert_eq!(report.files, ["flake.nix", "nix/shell.nix"]);
    assert_eq!(report.inputs, ["flake.lock", "flake.nix", "nix"]);
    assert!(report.variables.iter().any(|name| name == "PATH"));

    let error = store.capture(&spec, report.identity, bounds()).await;
    assert_eq!(problem(error.unwrap_err()), P::Unavailable, "no nix");
    world.write("nix/shell.nix", "2");
    let error = store.capture(&spec, report.identity, bounds()).await;
    assert_eq!(problem(error.unwrap_err()), P::DirtySource);
    world.commit();
    let error = store.capture(&spec, report.identity, bounds()).await;
    assert_eq!(problem(error.unwrap_err()), P::SourceChanged);
    let outside = EnvironmentSpec {
        inputs: vec!["../secret".to_owned()],
        ..spec
    };
    let error = store.inspect(&outside, bounds()).await;
    assert_eq!(problem(error.unwrap_err()), P::InvalidRequest);
}
