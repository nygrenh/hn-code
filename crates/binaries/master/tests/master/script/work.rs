//! What scripts do under a policy that allows edits and commands.
use serde_json::json;

use super::{
    provider::DONE,
    world::{Defaults, World},
};

#[tokio::test(flavor = "multi_thread")]
async fn a_script_reads_edits_and_runs_and_the_model_sees_only_what_it_printed() {
    let mut world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let code = r#"
before = await tools.read_file(path="README")
await tools.edit(path="README", old="hello", new="goodbye")
ran = await tools.run_command(command="cat README")
print("was", before["text"].count("hello"), "now", ran["output"], ran["exit_code"])
"#;
    world.model.script(code);
    let turn = world.turn(&session).await;
    assert_eq!(turn.finished()["outcome"], "completed", "{turn:?}");
    assert_eq!(turn.of("block").last().unwrap()["text"], DONE);
    assert_eq!(world.read("README"), "goodbye\n");
    assert!(world.model.last_result().contains("was 1 now goodbye"));
    assert_eq!(turn.children(), [&json!({ "ok": 3 })]);
    let changes = &turn.finished()["changes"];
    assert_eq!(changes["files"][0]["path"], "README", "{changes}");
    let request = world.model.last_request();
    let tools = request["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1, "only the script tool is offered");
    assert_eq!(tools[0]["function"]["name"], "run_script");
    world.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_finds_project_files_without_ignored_ones() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let code = r#"
await tools.write(path=".gitignore", content="out/\n")
await tools.write(path="out/made.txt", content="hello\n")
found = await tools.find_files()
print([file["path"] for file in found["files"]], found["files"][1]["size"], found["truncated"])
every = await tools.find_files(pattern="*.txt", include_ignored=True)
print([file["path"] for file in every["files"]])
hits = await tools.search(pattern="hello")
print(hits["total"], hits["matches"])
"#;
    let told = world.script(&session, code).await;
    assert!(told.contains("['.gitignore', 'README'] 6 False"), "{told}");
    assert!(told.contains("['out/made.txt']"), "{told}");
    assert!(
        told.contains("1 [{'path': 'README', 'line': 1, 'text': 'hello'}]"),
        "{told}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_chains_a_search_a_gather_of_reads_and_edits() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    for name in ["a:1.txt", "b.txt"] {
        std::fs::write(world.repo.join(name), "one\nold name\n").unwrap();
    }
    let code = r#"
import asyncio
found = await tools.search(pattern="old name")
files = await asyncio.gather(*[tools.read_file(path=c["path"]) for c in found["counts"]])
print("lines", [file["total_lines"] for file in files])
done = [await tools.edit(path=hit["path"], old=hit["text"], new="new name") for hit in found["matches"]]
print([(d["path"], d["changes"]) for d in done])
async def read(path):
    try:
        return await tools.read_file(path=path)
    except RuntimeError:
        print("skipped", path)
kept = await asyncio.gather(read("b.txt"), read("gone.txt"))
print(kept[0]["text"], kept[1])
"#;
    let told = world.script(&session, code).await;
    assert!(told.contains("lines [2, 2]"), "{told}");
    let changes = "[{'line': 2, 'added': 1, 'removed': 1}]";
    let edits = format!("[('a:1.txt', {changes}), ('b.txt', {changes})]");
    assert!(told.contains(&edits), "{told}");
    assert!(told.contains("new name\n None"), "{told}");
    let line = "1 call failed and the script went on: read_file gone.txt (";
    assert!(
        told.contains(line) && told.contains("does not exist)"),
        "{told}"
    );
    assert_eq!(world.read("a:1.txt"), "one\nnew name\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_command_is_a_result_and_its_output_stays_readable() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let code = r#"
ran = await tools.run_command(command="seq 1 300000; exit 3")
print("exit", ran["exit_code"], "size", len(ran["output"]))
print("ref", ran["call_id"])
page = read_output(ran["call_id"], offset=0, limit=8)
print(page["text"].split(), page["captured_bytes"])
"#;
    let told = world.script(&session, code).await;
    assert!(told.contains("exit 3 size"), "{told}");
    assert!(told.contains("['1', '2', '3', '4'] 1988895"), "{told}");
    assert!(!told.contains("truncated results"), "{told}");
    let id = told
        .split("ref ")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    let later = format!("print(read_output({id:?}, offset=1988888)[\"text\"])");
    let told = world.script(&session, &later).await;
    assert!(
        told.contains("300000"),
        "a later turn reads the end: {told}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_that_fails_keeps_its_effects_and_drops_its_stored_values() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let code = r#"
await tools.write(path="made.txt", content="kept")
store("lost", 1)
raise ValueError("after the write")
"#;
    let told = world.script(&session, code).await;
    assert_eq!(world.read("made.txt"), "kept");
    assert!(told.contains("after the write"), "{told}");
    let told = world
        .script(&session, "print('lost is', load('lost'))")
        .await;
    assert!(told.contains("lost is None"), "{told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn stored_values_reach_later_scripts_and_turns_of_the_same_session() {
    let mut world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    world.model.script("store('seen', {'n': [1, 2]})");
    world.model.script("print('same turn', load('seen'))");
    let turn = world.turn(&session).await;
    assert_eq!(turn.finished()["rounds"], 3, "{turn:?}");
    let told = world.model.last_result();
    assert!(told.contains("same turn {'n': [1, 2]}"), "{told}");
    world.stop().await;
    world.restart().await;
    let told = world
        .script(&session, "print('next turn', load('seen'))")
        .await;
    assert!(told.contains("next turn {'n': [1, 2]}"), "{told}");
    let other = world.session("agent").await;
    let told = world
        .script(&other, "print('elsewhere', load('seen'))")
        .await;
    assert!(told.contains("elsewhere None"), "{told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn fifty_reads_run_in_one_gather() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("ask").await;
    for n in 0..50 {
        std::fs::write(
            world.repo.join(format!("f{n}.txt")),
            format!("number {n}\n"),
        )
        .unwrap();
    }
    let code = r#"
import asyncio
files = await asyncio.gather(*[tools.read_file(path=f"f{n}.txt") for n in range(50)])
print("in order", all(f"number {n}\n" in file["text"] for n, file in enumerate(files)), len(files))
"#;
    let told = world.script(&session, code).await;
    assert!(told.contains("in order True 50"), "{told}");
    let history = world.history(&session).await;
    assert_eq!(history.children(), [&json!({ "ok": 50 })]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_cannot_start_does_not_block_the_next_one() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let failing = ["exec", &session, "--cwd", "missing", "--wait", "--", "true"];
    let failed = world.dirs.cli(&failing, "").await;
    assert_ne!(failed.code, 0, "{failed:?}");
    let next = ["exec", &session, "--wait", "--", "echo", "next"];
    let ran = world.dirs.cli(&next, "").await;
    assert_eq!(ran.code, 0, "{ran:?}\n{}", world.dirs.logs());
    assert!(ran.stdout.contains("next"), "{ran:?}");
    let code = r#"print("then", (await tools.run_command(command="echo script"))["output"])"#;
    let told = world.script(&session, code).await;
    assert!(told.contains("then script"), "{told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_later_turn_lists_the_calls_of_an_earlier_script() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let code = r#"
await tools.read_file(path="README")
ran = await tools.run_command(command="echo out; exit 4")
"#;
    world.script(&session, code).await;
    let turn = world.history(&session).await.finished()["turn"]
        .as_str()
        .expect("turn id")
        .to_owned();
    let code = format!(
        r#"
script = read_output({turn:?}, kind="scripts")["rows"][0]
print("script", script["tool"], script["calls"])
page = read_output(script["call_id"], kind="calls", limit=5000)
rows = page["rows"]
while page["next_cursor"]:
    page = read_output(script["call_id"], kind="calls", limit=5000, cursor=page["next_cursor"])
    rows += page["rows"]
print([(row["tool"], row["status"], row["exit_code"]) for row in rows], page["total"])
print("kept", read_output(rows[1]["call_id"])["text"])
"#
    );
    let told = world.script(&session, &code).await;
    assert!(told.contains("script run_script 2"), "{told}");
    assert!(
        told.contains("[('read_file', 'ok', None), ('run_command', 'error', 4)] 2"),
        "{told}"
    );
    assert!(told.contains("kept out"), "{told}");
    let other = world.session("agent").await;
    let foreign = format!("read_output({turn:?}, kind=\"scripts\")");
    world.model.script(&foreign);
    world.turn(&other).await;
    let told = world.model.last_result();
    assert!(told.contains("Error"), "another session's turn: {told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_deepest_value_a_script_may_store_is_accepted_by_the_store() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let code = r#"
value = 1
for _ in range(39):
    value = {"k": value}
store("deep", value)
try:
    store("deeper", {"k": value})
except ValueError as e:
    print(e)
"#;
    let told = world.script(&session, code).await;
    assert!(told.contains("deeper than 40 levels"), "{told}");
    let told = world
        .script(
            &session,
            "print('kept', load('deep')['k'] is not None, load('deeper'))",
        )
        .await;
    assert!(told.contains("kept True None"), "{told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_truncated_search_is_told_the_same_live_and_after_a_restart() {
    let mut world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    std::fs::write(world.repo.join("many.txt"), "needle\n".repeat(300)).unwrap();
    let code = r#"
some = await tools.search(pattern="needle")
every = await tools.search(pattern="needle", max_matches=300)
count = await tools.search(pattern="needle", count_only=True)
print(len(some["matches"]), some["total"], len(every["matches"]), every["total"], count["counts"], len(count["matches"]))
"#;
    let told = world.script(&session, code).await;
    assert!(
        told.contains("200 None 300 300 [{'path': 'many.txt', 'count': 300}] 0"),
        "{told}"
    );
    let line = "\ntruncated results, data is missing: search (match_limit)";
    assert!(told.ends_with(line), "{told}");
    world.stop().await;
    world.restart().await;
    // This turn calls nothing, so the newest result is the replayed one.
    world.turn(&session).await;
    assert_eq!(world.model.last_result(), told);
    world.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn clear_knows_everything_a_working_master_and_its_client_keep() {
    let mut world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let code = "print((await tools.run_command(command='echo made'))['output'])";
    assert!(world.script(&session, code).await.contains("made"));
    let known = world.dirs.known_entries();
    for name in ["script-host", "environments", "sessions", "client.db"] {
        assert!(known.iter().any(|entry| entry == name), "{name}: {known:?}");
    }
    world.stop().await;
    world.dirs.known_entries();
}
