//! `sessions files`: whole folders, exact bytes, JSON and refusals.

use serde_json::Value;

use crate::common::Env;
use crate::fake::{FakeMaster, Options};
use crate::files_script::{MANY, ODD, content};
use crate::script::SESSION;

async fn paired() -> (Env, FakeMaster) {
    let fake = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    env.pair(&fake).await;
    (env, fake)
}

async fn json(env: &Env, path: &str) -> Value {
    let session = SESSION.to_string();
    let args = ["--json", "sessions", "files", &session, path];
    env.run(&args, "").await.json()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_of_several_pages_is_listed_whole() {
    let (env, _fake) = paired().await;
    let session = SESSION.to_string();
    let run = env.run(&["sessions", "files", &session, "many"], "").await;
    assert_eq!((run.code, run.stdout.lines().count()), (0, MANY));
    assert!(run.stdout.lines().last().unwrap().starts_with("1099  "));
    let listed = json(&env, "many").await;
    let entries = listed["folder"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), MANY);
    assert_eq!(entries[1099]["path"], "many/1099");
}

#[tokio::test(flavor = "multi_thread")]
async fn names_never_reach_the_output_raw() {
    let (env, _fake) = paired().await;
    let session = SESSION.to_string();
    let run = env.run(&["sessions", "files", &session], "").await;
    assert_eq!(run.code, 0, "{run:?}");
    assert!(!run.stdout.contains('\u{1b}'));
    assert!(run.stdout.contains("odd\\u{1b}[31m.txt"), "{}", run.stdout);
    assert!(run.stdout.contains("many/ "), "{}", run.stdout);
    assert!(run.stdout.contains("This name cannot be opened"));
    let listed = json(&env, "").await;
    let entries = listed["folder"]["entries"].as_array().unwrap();
    assert_eq!(entries[0]["path"], Value::Null);
    assert_eq!(entries[0]["exact_name"], false);
    assert_eq!(entries[4]["name"], ODD);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_redirected_file_keeps_its_exact_bytes() {
    let (env, _fake) = paired().await;
    let session = SESSION.to_string();
    let bytes = |path: &'static str| env.run_bytes(["sessions", "files", &session, path]);
    assert_eq!(Some(bytes("raw.bin").await), content("raw.bin"));
    assert_eq!(Some(bytes("notes.md").await), content("notes.md"));
}

#[tokio::test(flavor = "multi_thread")]
async fn json_gives_text_or_says_that_there_is_none() {
    let (env, _fake) = paired().await;
    let file = json(&env, "notes.md").await;
    let text = String::from_utf8(content("notes.md").unwrap()).unwrap();
    assert_eq!(file["file"]["text"], text);
    let file = json(&env, "raw.bin").await;
    assert_eq!(file["file"]["text"], Value::Null);
    assert_eq!(file["file"]["size"], 200_000);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_folder_and_every_refusal_say_what_is_wrong() {
    let (env, _fake) = paired().await;
    let session = SESSION.to_string();
    let gone = SESSION.to_string().replace('0', "f");
    for (session, path, code, said) in [
        (&session, "empty", 0, "this folder is empty"),
        (&session, "gone.txt", 5, "no longer exists"),
        (&session, "secret", 5, "not allowed to read this"),
        (&session, "busy.log", 5, "the file keeps changing"),
        (&gone, "", 5, "the session no longer exists"),
    ] {
        let run = env.run(&["sessions", "files", session, path], "").await;
        assert_eq!((run.code, run.stdout.as_str()), (code, ""), "{run:?}");
        assert!(run.stderr.contains(said), "{path}: {}", run.stderr);
    }
}
