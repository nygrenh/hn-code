//! Captures with a real Nix. They add paths and roots to its store, so they run only on
//! request; `scripts/test_real_nix.sh` gives them a private one. Nothing is downloaded.
use std::{fs, path::Path, path::PathBuf, sync::Arc, time::Duration, time::Instant};

use hn_code_env_nix::{
    CapturedEnvironment, Control, ErrorKind, Freshness, VariableAllowlist, locate_nix,
    re_exports::CancellationToken,
};

use crate::fixture::{World, capture, control, inspect, until};

const SYSTEM: &str = if cfg!(target_arch = "x86_64") {
    "x86_64-linux"
} else {
    "aarch64-linux"
};
/// A directory every garbage collection root is registered in.
const ROOTS: &str = "/nix/var/nix/gcroots/auto";

/// Set to run these tests against whatever store is at `/nix`.
const REQUEST: &str = "HN_CODE_TEST_REAL_NIX";

/// The world and a bash that is in the store already.
fn world() -> Option<(World, String)> {
    if std::env::var_os(REQUEST).is_none() {
        eprintln!("skipped: writes to the nix store; run scripts/test_real_nix.sh");
        return None;
    }
    let nix = locate_nix();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let bash = std::env::split_paths(&path)
        .map(|directory| directory.join("bash"))
        .filter_map(|program| fs::canonicalize(program).ok())
        .find(|program| program.starts_with("/nix/store") && program.ends_with("bin/bash"));
    let (Some(nix), Some(bash)) = (nix, bash) else {
        eprintln!("skipped: needs nix and a bash of its store on PATH");
        return None;
    };
    let bash = bash.ancestors().nth(2)?.to_str()?.to_owned();
    Some((World::new(Some(nix)), bash))
}

/// A shell with `extra` attributes; needs only bash.
fn shell(bash: &str, extra: &str) -> String {
    format!(
        r#"{{ sub }}: let bash = builtins.appendContext "{bash}" {{ "{bash}".path = true; }}; in {{
  devShells.{SYSTEM}.default = derivation {{
    name = "fixture"; system = "{SYSTEM}"; outputs = [ "out" ];
    builder = "${{bash}}/bin/bash"; args = [ "-c" "exit 1" ];
    PATH = "${{bash}}/bin";
    {extra}
  }};
}}
"#
    )
}

fn flake(world: &World, shell: &str) {
    let marker = world.dir.path().join("trusted");
    let flake = format!(
        r#"{{
  inputs.sub.url = "path:./sub";
  nixConfig.post-build-hook = "{}";
  outputs = {{ self, sub }}: import ./nix/shell.nix {{ inherit sub; }};
}}"#,
        marker.display()
    );
    world.write("flake.nix", &flake);
    world.write(
        "sub/flake.nix",
        "{ outputs = _: { value = \"from-sub\"; }; }",
    );
    world.write("nix/shell.nix", shell);
    let locked = r#""locked":{"path":"./sub","type":"path"},"original":{"path":"./sub","type":"path"},"parent":[]"#;
    let lock = format!(
        r#"{{"nodes":{{"root":{{"inputs":{{"sub":"sub"}}}},"sub":{{{locked}}}}},"root":"root","version":7}}"#
    );
    world.write("flake.lock", &lock);
    world.commit();
}

/// The registered roots inside `directory`.
fn roots(directory: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(ROOTS).unwrap().filter_map(Result::ok);
    let targets = entries.filter_map(|entry| fs::read_link(entry.path()).ok());
    // Nix resolves the directory before it registers a link in it.
    let directory = fs::canonicalize(directory).unwrap();
    targets
        .filter(|link| link.starts_with(&directory) && link.exists())
        .collect()
}

fn value<'a>(environment: &'a CapturedEnvironment, name: &str) -> Option<&'a str> {
    environment
        .variables()
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value)
}

#[tokio::test]
async fn a_capture_is_filtered_bound_rooted_and_survives_a_restart() {
    let Some((world, bash)) = world() else { return };
    let hook = world.dir.path().join("hook");
    let extra = format!(
        r#"CC = sub.value; API_TOKEN = "s3cret"; OTHER = "x"; shellHook = "touch {0}; export CC=hook";"#,
        hook.display()
    );
    flake(&world, &shell(&bash, &extra));
    let environments = world.open().await;
    let request = world.request(&["nix", "sub"]);
    let captured = capture(&environments, &request).await.unwrap();
    assert_eq!(
        value(&captured, "PATH"),
        Some(format!("{bash}/bin").as_str())
    );
    assert_eq!(value(&captured, "CC"), Some("from-sub"));
    assert_eq!(captured.variables().count(), 2, "{captured:?}");
    assert!(!hook.exists(), "the shell hook ran");
    let environment = captured.environment().unwrap();
    assert!(environment.explicit().any(|(name, _)| name == "PATH"));

    let again = capture(&environments, &request).await.unwrap();
    assert!(Arc::ptr_eq(&captured, &again));
    assert_eq!(world.kept().len(), 1);
    assert_eq!(roots(world.dir.path()).len(), 1);
    let identity = captured.identity();
    let error = environments.release(identity).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InUse);
    drop((captured, again, environments));

    let environments = world.open().await;
    let restored = environments.get(identity).unwrap();
    assert_eq!(value(&restored, "CC"), Some("from-sub"));
    let bounds = control();
    let probe = environments.probe(&request, restored.source(), &bounds);
    assert_eq!(probe.await.unwrap(), Freshness::Unchanged);
    drop(restored);
    environments.release(identity).await.unwrap();
    assert!(roots(world.dir.path()).is_empty());
    assert!(world.kept().is_empty());
    let error = environments.release(identity).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
}

#[tokio::test]
async fn a_changed_import_gives_another_identity_and_damage_is_not_loaded() {
    let Some((world, bash)) = world() else { return };
    let environments = world.open().await;
    let request = world.request(&["nix", "sub"]);
    flake(&world, &shell(&bash, "CC = \"one\";"));
    let one = capture(&environments, &request).await.unwrap().identity();
    flake(&world, &shell(&bash, "CC = \"two\";"));
    let two = capture(&environments, &request).await.unwrap().identity();
    assert_ne!(one, two);
    assert_eq!(environments.identities().len(), 2);
    let damaged = environments.get(one).unwrap();
    drop(environments);
    let file = world
        .kept()
        .into_iter()
        .map(|directory| directory.join("environment.json"))
        .find(|file| fs::read_to_string(file).unwrap().contains("\"one\""))
        .unwrap();
    let text = fs::read_to_string(&file)
        .unwrap()
        .replace("\"one\"", "\"six\"");
    fs::write(&file, text).unwrap();
    drop(damaged);
    let environments = world.open().await;
    assert_eq!(environments.identities(), [two]);
    environments.release(two).await.unwrap();
    assert!(roots(world.dir.path()).is_empty());
}

#[tokio::test]
async fn what_the_snapshot_does_not_bind_is_refused() {
    let Some((world, bash)) = world() else { return };
    let environments = world.open().await;
    flake(&world, &shell(&bash, ""));
    let error = capture(&environments, &world.request(&["sub"]))
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Evaluation);
    assert!(error.to_string().contains("nix/shell.nix"), "{error}");

    let request = world.request(&["nix", "sub"]);
    let nix = fs::canonicalize(locate_nix().unwrap()).unwrap();
    let nix = nix.ancestors().nth(2).unwrap().display().to_string();
    let unknown = format!("CC = \"{nix}/bin/nix\";");
    flake(&world, &shell(&bash, &unknown));
    let error = capture(&environments, &request).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnpinnedSource, "{error}");

    flake(
        &world,
        &shell(&bash, "CC = builtins.readFile /etc/hostname;"),
    );
    let error = capture(&environments, &request).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Evaluation, "impure: {error}");

    flake(&world, &shell(&bash, ""));
    world.write(
        "flake.lock",
        r#"{"nodes":{"root":{}},"root":"root","version":7}"#,
    );
    world.commit();
    let error = capture(&environments, &request).await.unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::UnpinnedSource,
        "stale lock: {error}"
    );
    assert!(world.kept().is_empty());
}

#[tokio::test]
async fn a_cancelled_build_keeps_nothing() {
    let Some((world, bash)) = world() else { return };
    let environments = world.open().await;
    let name = world.dir.path().file_name().unwrap().to_str().unwrap();
    let slow = format!(
        r#"dep = derivation {{ name = "slow"; system = "{SYSTEM}"; builder = "${{bash}}/bin/bash"; args = [ "-c" "while :; do :; done # {name}" ]; }};"#
    );
    let builds = || {
        let ids = fs::read_dir("/proc").unwrap().filter_map(Result::ok);
        let mut lines = ids.filter_map(|entry| fs::read(entry.path().join("cmdline")).ok());
        lines.any(|line| String::from_utf8_lossy(&line).contains(&format!("done # {name}")))
    };
    flake(&world, &shell(&bash, &slow));
    let request = world.request(&["nix", "sub"]);
    let snapshot = inspect(&environments, &request).await.unwrap();
    let token = CancellationToken::new();
    let control = Control::new(token.clone(), Instant::now() + Duration::from_secs(60));
    let stop = async {
        until("the build", builds).await;
        token.cancel();
    };
    let (captured, ()) = tokio::join!(environments.capture(&request, snapshot, &control), stop);
    assert_eq!(captured.unwrap_err().kind(), ErrorKind::Cancelled);
    // The daemon ends it once its client is gone.
    until("the end of the build", || !builds()).await;
    assert!(world.kept().is_empty());
    assert!(roots(world.dir.path()).is_empty());
}

#[tokio::test]
async fn only_named_variables_are_kept() {
    let Some((world, bash)) = world() else { return };
    let environments = world.open().await;
    flake(&world, &shell(&bash, "MY_FLAG = \"1\"; CC = \"gcc\";"));
    let allowed = VariableAllowlist::new(["MY_FLAG".to_owned()]).unwrap();
    let request = world.request_with(&["nix", "sub"], allowed);
    let captured = capture(&environments, &request).await.unwrap();
    let names: Vec<_> = captured.variables().map(|(name, _)| name).collect();
    assert_eq!(names, ["MY_FLAG", "PATH"]);
    let identity = captured.identity();
    drop(captured);
    environments.release(identity).await.unwrap();
}
