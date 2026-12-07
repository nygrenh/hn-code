//! `client.db` registry, devices, invites, several masters and the offline cache.

use serde_json::Value;

use crate::common::{Env, Run};
use crate::fake::{FakeMaster, Options, Seen};
use crate::pairing_script::{CODE, CONSUMED, CREATED, INVITE, PHONE};
use crate::script::{PROJECT, SESSION};

const KEY: &str = "00000000-0000-4000-8000-0000000000a1";

async fn paired() -> (Env, FakeMaster) {
    let fake = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    env.pair(&fake).await;
    (env, fake)
}

/// The JSON error object on the last stderr line.
fn error(run: &Run) -> Value {
    serde_json::from_str(run.stderr.lines().last().unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_ls_rename_and_revoke_and_the_last_device_is_a_conflict() {
    let (env, fake) = paired().await;
    let listed = env.run(&["--json", "devices", "ls"], "").await.json();
    let devices = listed["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 2, "{listed}");
    assert_eq!(devices[0]["name"], "laptop");
    assert_eq!(devices[0]["this_device"], true);
    assert_eq!(devices[1]["id"], PHONE.to_string());
    assert_eq!(devices[1]["kind"], "mobile");
    let text = env.run(&["devices", "ls"], "").await;
    assert!(text.stdout.contains("(this device)"), "{text:?}");

    let renamed = env
        .run(&["--json", "devices", "rename", "phone", "tablet"], "")
        .await
        .json();
    assert_eq!(renamed["device"]["name"], "tablet");
    let prefix: String = PHONE.to_string().chars().take(8).collect();
    let revoked = env
        .run(&["--json", "devices", "revoke", &prefix], "")
        .await
        .json();
    assert!(revoked["device"]["revoked_at"].is_string(), "{revoked}");

    // Only this device is active now: the master refuses.
    let last = env
        .run(&["--json", "devices", "revoke", "laptop"], "")
        .await;
    assert_eq!(last.code, 12, "{last:?}");
    assert_eq!(error(&last)["error"]["kind"], "conflict");
    assert!(
        error(&last)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("last active device"),
        "{last:?}"
    );
    let unknown = env.run(&["devices", "revoke", "nobody"], "").await;
    assert_eq!(unknown.code, 2, "{unknown:?}");
    let me = fake.seen().into_iter().find_map(|seen| match seen {
        Seen::RevokeDevice(device) if device != PHONE => Some(device),
        _ => None,
    });
    assert!(me.is_some(), "the refused revoke reached the master");
    assert!(
        fake.seen()
            .contains(&Seen::RenameDevice(String::from("tablet"))),
        "{:?}",
        fake.seen()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn invites_create_prints_the_uri_only_on_stdout_and_never_logs_the_code() {
    let (mut env, fake) = paired().await;
    env.set("HN_CODE_LOG", "trace");
    let code: String = CODE.iter().map(|byte| format!("{byte:02x}")).collect();
    let created = env
        .run(
            &["invites", "create", "--label", "phone", "--ttl", "120"],
            "",
        )
        .await;
    assert_eq!(created.code, 0, "{created:?}");
    let uri = created.stdout.trim();
    assert!(uri.starts_with("hn-code://pair?"), "{created:?}");
    assert!(uri.contains(&code), "the URI carries the code: {uri}");
    assert!(
        !created.stderr.contains(&code),
        "the code reached the log: {}",
        created.stderr
    );
    assert!(fake.seen().contains(&Seen::CreateInvite {
        label: String::from("phone"),
        ttl_s: 120,
    }));

    let json = env.run(&["--json", "invites", "create"], "").await;
    assert!(!json.stderr.contains(&code), "{}", json.stderr);
    let json = json.json();
    assert_eq!(json["invite"]["id"], CREATED.to_string());
    assert_eq!(json["invite"]["master"], fake.id().to_string());
    assert!(json["invite"]["uri"].as_str().unwrap().contains(&code));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_keyed_invite_rerun_after_the_invite_was_used_exits_12() {
    let (env, _fake) = paired().await;
    let consumed = env
        .run(
            &[
                "--json",
                "--idempotency-key",
                KEY,
                "invites",
                "create",
                "--label",
                CONSUMED,
            ],
            "",
        )
        .await;
    assert_eq!(consumed.code, 12, "{consumed:?}");
    assert_eq!(error(&consumed)["error"]["kind"], "conflict");
    assert!(consumed.stdout.is_empty(), "no code was printed");
}

#[tokio::test(flavor = "multi_thread")]
async fn invites_ls_and_revoke() {
    let (env, fake) = paired().await;
    let listed = env.run(&["--json", "invites", "ls"], "").await.json();
    assert_eq!(listed["invites"][0]["id"], INVITE.to_string());
    assert_eq!(listed["invites"][0]["label"], "tablet");
    assert!(listed["invites"][0].get("code").is_none(), "{listed}");
    let revoked = env
        .run(&["--json", "invites", "revoke", &INVITE.to_string()], "")
        .await
        .json();
    assert_eq!(revoked["revoked"], INVITE.to_string());
    assert_eq!(revoked["replayed"], false);
    assert!(fake.seen().contains(&Seen::RevokeInvite(INVITE)));
}

#[tokio::test(flavor = "multi_thread")]
async fn masters_set_auto_connect_off_is_stored_and_commands_still_connect() {
    let (env, _fake) = paired().await;
    let set = env
        .run(
            &["--json", "masters", "set", "fake", "--auto-connect", "off"],
            "",
        )
        .await
        .json();
    assert_eq!(set["master"]["auto_connect"], false);
    let listed = env.run(&["--json", "masters", "ls"], "").await.json();
    assert_eq!(listed["masters"][0]["auto_connect"], false);
    let sessions = env.run(&["--json", "sessions", "ls"], "").await.json();
    assert_eq!(sessions["source"], "master");
    assert_eq!(sessions["sessions"][0]["id"], SESSION.to_string());
    let unknown = env
        .run(&["masters", "set", "nope", "--auto-connect", "on"], "")
        .await;
    assert_eq!(unknown.code, 2, "{unknown:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn masters_rm_revoke_revokes_this_device_first_and_a_refusal_keeps_the_master() {
    let (env, fake) = paired().await;
    // Revoke the phone so this device is the last active one.
    let phone: String = PHONE.to_string().chars().take(8).collect();
    let revoked = env.run(&["devices", "revoke", &phone], "").await;
    assert_eq!(revoked.code, 0, "{revoked:?}");
    let refused = env
        .run(&["--json", "masters", "rm", "fake", "--revoke"], "")
        .await;
    assert_eq!(refused.code, 12, "{refused:?}");
    let listed = env.run(&["--json", "masters", "ls"], "").await.json();
    assert_eq!(
        listed["masters"].as_array().unwrap().len(),
        1,
        "nothing was forgotten"
    );

    let (env, fake2) = paired().await;
    let removed = env
        .run(&["--json", "masters", "rm", "fake", "--revoke"], "")
        .await
        .json();
    assert_eq!(removed["revoked"], true);
    assert!(
        fake2
            .seen()
            .iter()
            .any(|seen| matches!(seen, Seen::RevokeDevice(device) if *device != PHONE)),
        "{:?}",
        fake2.seen()
    );
    let listed = env.run(&["--json", "masters", "ls"], "").await.json();
    assert!(listed["masters"].as_array().unwrap().is_empty());
    drop(fake);
}

#[tokio::test(flavor = "multi_thread")]
async fn sessions_ls_groups_two_masters_by_master_and_project() {
    let first = FakeMaster::start(Options::default()).await;
    let second = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    env.pair_as(&first, "alpha").await;
    env.pair_as(&second, "beta").await;
    let listed = env.run(&["--json", "sessions", "ls"], "").await.json();
    let masters = listed["masters"].as_array().unwrap();
    assert_eq!(masters.len(), 2, "{listed}");
    let mut labels: Vec<&str> = masters
        .iter()
        .map(|master| master["label"].as_str().unwrap())
        .collect();
    labels.sort_unstable();
    assert_eq!(labels, ["alpha", "beta"]);
    for master in masters {
        assert_eq!(master["source"], "master");
        assert_eq!(master["projects"][0]["id"], PROJECT.to_string());
        assert_eq!(master["projects"][0]["name"], "hn-code");
        assert_eq!(
            master["projects"][0]["sessions"][0]["id"],
            SESSION.to_string()
        );
    }
    let text = env.run(&["sessions", "ls"], "").await;
    assert_eq!(text.code, 0, "{text:?}");
    assert!(text.stdout.lines().any(|line| line == "alpha"), "{text:?}");
    assert!(text.stdout.contains("\n  hn-code\n    "), "{text:?}");
    // --master picks one and keeps the flat shape.
    let one = env
        .run(&["--json", "--master", "beta", "sessions", "ls"], "")
        .await
        .json();
    assert_eq!(one["sessions"][0]["id"], SESSION.to_string());
    // Every other command still needs a choice.
    let ambiguous = env.run(&["projects", "ls"], "").await;
    assert_eq!(ambiguous.code, 2, "{ambiguous:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_offline_master_lists_its_cached_sessions_marked_as_cache() {
    let online = FakeMaster::start(Options::default()).await;
    let offline = FakeMaster::start(Options::default()).await;
    let mut env = Env::new();
    env.pair_as(&online, "up").await;
    env.pair_as(&offline, "down").await;
    // One live listing fills the cache of both masters.
    let live = env.run(&["--json", "sessions", "ls"], "").await.json();
    assert_eq!(live["masters"].as_array().unwrap().len(), 2, "{live}");
    drop(offline);
    env.set("HN_CODE_TIMEOUT", "5");

    let cached = env
        .run(&["--json", "--master", "down", "sessions", "ls"], "")
        .await
        .json();
    assert_eq!(cached["source"], "cache", "{cached}");
    assert_eq!(cached["sessions"][0]["id"], SESSION.to_string());
    let text = env.run(&["--master", "down", "sessions", "ls"], "").await;
    assert_eq!(text.code, 0, "{text:?}");
    assert!(text.stdout.contains("first"), "{text:?}");
    assert!(text.stderr.contains("offline"), "{text:?}");

    let grouped = env.run(&["--json", "sessions", "ls"], "").await.json();
    let sources: Vec<(&str, &str)> = grouped["masters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|master| {
            (
                master["label"].as_str().unwrap(),
                master["source"].as_str().unwrap(),
            )
        })
        .collect();
    assert!(sources.contains(&("up", "master")), "{grouped}");
    assert!(sources.contains(&("down", "cache")), "{grouped}");
    // Reads that need the master still fail as unreachable.
    let projects = env.run(&["--master", "down", "projects", "ls"], "").await;
    assert_eq!(projects.code, 4, "{projects:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_a_known_master_again_updates_its_endpoints_and_keeps_its_name() {
    let fake = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    // The first link also lists an endpoint nobody listens on.
    let stale = format!("{}&endpoint=ws%3A%2F%2F127.0.0.1%3A1", fake.invite_uri());
    let first = env
        .run(
            &["masters", "add", "--label", "home"],
            &format!("{stale}\n"),
        )
        .await;
    assert_eq!(first.code, 0, "{first:?}");
    assert!(first.stdout.starts_with("paired with home"), "{first:?}");
    let before = env.run(&["--json", "masters", "ls"], "").await.json();
    assert_eq!(
        before["masters"][0]["endpoints"].as_array().unwrap().len(),
        2
    );

    let again = env
        .run(&["masters", "add"], &format!("{}\n", fake.invite_uri()))
        .await;
    assert_eq!(again.code, 0, "{again:?}");
    assert!(again.stdout.starts_with("updated home"), "{again:?}");
    let after = env.run(&["--json", "masters", "ls"], "").await.json();
    let masters = after["masters"].as_array().unwrap();
    assert_eq!(masters.len(), 1, "{after}");
    assert_eq!(masters[0]["endpoints"].as_array().unwrap().len(), 1);
    assert_eq!(
        masters[0]["label"], "home",
        "an unnamed re-pair keeps the name"
    );
    let json = env
        .run(
            &["--json", "masters", "add"],
            &format!("{}\n", fake.invite_uri()),
        )
        .await
        .json();
    assert_eq!(json["updated"], true);
    // The new credential works.
    assert_eq!(env.run(&["projects", "ls"], "").await.code, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_re_pairing_keeps_the_stored_master() {
    let fake = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    let stale = format!("{}&endpoint=ws%3A%2F%2F127.0.0.1%3A1", fake.invite_uri());
    env.run(&["masters", "add"], &format!("{stale}\n")).await;
    let wrong = fake
        .invite_uri()
        .replace(&"c0".repeat(16), &"00".repeat(16));
    let run = env.run(&["masters", "add"], &format!("{wrong}\n")).await;
    assert_eq!(run.code, 6, "{run:?}");
    let listed = env.run(&["--json", "masters", "ls"], "").await.json();
    assert_eq!(
        listed["masters"][0]["endpoints"].as_array().unwrap().len(),
        2
    );
}
