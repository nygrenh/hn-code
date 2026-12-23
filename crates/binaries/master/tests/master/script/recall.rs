//! A result is there for the next script, whatever ended the one that got it.
use std::path::Path;

use super::world::{Defaults, World};
use crate::tools::text;

/// A slow command that leaves a line in `ran` each time it runs.
const COMMAND: &str = "echo run >> ran; seq 1 9000";

/// The ids the model was shown a way to recall, in order.
fn shown(told: &str) -> Vec<String> {
    let parts = told.split("recall(\"").skip(1);
    parts
        .map(|part| part.split('"').next().unwrap().to_owned())
        .collect()
}

/// Everything the newest request says, apart from the system prompt.
fn context(world: &World) -> String {
    let request = world.model.last_request();
    let messages = request["messages"].as_array().unwrap();
    let texts = messages.iter().skip(1).map(|message| {
        let text = message["content"].as_str().unwrap_or_default();
        format!("{text}\n")
    });
    texts.collect()
}

fn runs(world: &World) -> usize {
    world.read("ran").lines().count()
}

/// Recalls the command by the first id in `told` and checks that it ran once.
async fn recall_first(world: &World, session: &str, told: &str) {
    let ids = shown(told);
    let id = ids.first().unwrap_or_else(|| panic!("no id in {told}"));
    let code = format!(
        "lines = recall({id:?})[\"output\"].splitlines()\nprint(\"got\", len(lines), lines[-1])"
    );
    let told = world.script(session, &code).await;
    assert!(told.contains("got 9000 9000"), "{told}");
    assert_eq!(runs(world), 1, "the command ran again");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_no_filter_showed_is_recalled_after_a_success() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let code = format!(
        r#"
r = await tools.run_command(command="{COMMAND}")
print([line for line in r["output"].splitlines() if "error" in line])
"#
    );
    let told = world.script(&session, &code).await;
    let line = format!("[kept: run_command \"{COMMAND}\", 42 KB, exit 0: recall(\"");
    assert!(told.contains(&line), "{told}");
    recall_first(&world, &session, &told).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_nonzero_exit_is_named_once_and_recalled_with_its_exit_code() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let code = format!(r#"r = await tools.run_command(command="{COMMAND}; exit 7")"#);
    let told = world.script(&session, &code).await;
    assert!(told.contains(", exit 7: recall(\""), "{told}");
    assert!(!told.contains("- call 0"), "named twice: {told}");
    let id = &shown(&told)[0];
    let again = format!("print(\"code\", recall({id:?})[\"exit_code\"])");
    let again = world.script(&session, &again).await;
    assert!(again.contains("code 7"), "{again}");
    recall_first(&world, &session, &told).await;
}

/// Six commands and nothing printed; the ids beyond the named ones are found by subject.
#[tokio::test(flavor = "multi_thread")]
async fn every_call_of_a_gather_is_recalled() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let gather = r#"
import asyncio
rs = await asyncio.gather(*[tools.run_command(command=f"echo {n} >> ran; echo out {n}") for n in range(6)])
"#;
    let told = world.script(&session, gather).await;
    assert_eq!(shown(&told).len(), 3, "{told}");
    assert!(
        told.contains("[kept: 3 more, which recent_calls() lists]"),
        "{told}"
    );
    let code = r#"
calls = recent_calls(tool="run_command", contains="echo out")
print("all", sorted([recall(call["call_id"])["output"].strip() for call in calls]))
"#;
    let told = world.script(&session, code).await;
    assert!(
        told.contains("all ['out 0', 'out 1', 'out 2', 'out 3', 'out 4', 'out 5']"),
        "{told}"
    );
    assert_eq!(runs(&world), 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_is_recalled_after_the_script_raised() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let code = format!(
        "r = await tools.run_command(command=\"{COMMAND}\")\nprint(int(r[\"output\"][:0]))"
    );
    let told = world.script(&session, &code).await;
    assert!(told.contains("ValueError"), "{told}");
    recall_first(&world, &session, &told).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_failed_gather_is_found_through_its_script() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let gather = r#"
import asyncio
rs = await asyncio.gather(*[tools.run_command(command=f"echo {n} >> ran; echo job {n}; exit {n % 2}") for n in range(12)])
raise RuntimeError("after all of them")
"#;
    let told = world.script(&session, gather).await;
    let script = told.split("recent_calls(script_id=\"").nth(1).unwrap();
    let script = script.split('"').next().unwrap();
    let code = format!(
        r#"
calls = recent_calls(script_id="{script}")
bad = [call for call in calls if call["exit_code"]]
texts = [recall(call["call_id"])["output"].strip() for call in calls]
print("found", len(calls), len(bad), sorted(texts)[:3], [call["status"] for call in bad][0])
"#
    );
    let told = world.script(&session, &code).await;
    assert!(
        told.contains("found 12 6 ['job 0', 'job 1', 'job 10'] error"),
        "{told}"
    );
    assert_eq!(runs(&world), 12);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_timed_out_command_gives_what_it_wrote() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let code =
        r#"await tools.run_command(command="echo run >> ran; echo early; sleep 60", timeout=1)"#;
    let told = world.script(&session, code).await;
    let id = &shown(&told)[0];
    let code = format!(
        "r = recall({id:?})\nprint(\"got\", r[\"output\"].strip(), r[\"exit_code\"], r[\"truncated\"], r[\"reason\"])"
    );
    let told = world.script(&session, &code).await;
    assert!(told.contains("got early None True timed_out"), "{told}");
    assert_eq!(runs(&world), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approved_command_is_recalled_after_a_later_denial() {
    let world = World::new(Defaults::Ask).await;
    let session = world.session("agent").await;
    let code = format!(
        "await tools.run_command(command=\"{COMMAND}\")\nawait tools.write(path=\"made\", content=\"x\")"
    );
    world.start(&session, &code).await;
    for (tool, answer) in [("run_command", "approve"), ("write", "deny")] {
        let approval = world
            .poll("the next approval", async || {
                let approval = world.approval(&session).await;
                (approval["tool"] == tool).then_some(approval)
            })
            .await;
        let id = text(&approval, &["approval"]);
        let answered = world.dirs.cli(&[answer, &session, &id], "").await;
        assert_eq!(answered.code, 0, "{answered:?}");
    }
    world.finished(&session, 1).await;
    let told = world.model.last_result();
    assert!(told.contains("denied"), "{told}");
    recall_first(&world, &session, &told).await;
    let denied = r#"
call = recent_calls(tool="write")[0]
try:
    recall(call["call_id"])
except RuntimeError as error:
    print(error)
"#;
    let told = world.script(&session, denied).await;
    assert!(told.contains("write never ran (denied)"), "{told}");
}

/// One finished command, one in progress.
fn half_done() -> String {
    format!(
        "await tools.run_command(command=\"{COMMAND}\")\nawait tools.run_command(command=\"echo begun; touch running; sleep 60\")"
    )
}

/// The next request names both commands; the finished one is recalled, the other in part.
async fn half_done_is_recalled(world: &World, session: &str) {
    world.turn(session).await;
    let told = context(world);
    let note = told
        .split("[Note from the system: the previous turn")
        .nth(1)
        .unwrap_or_else(|| panic!("no note in {told}"));
    assert!(
        note.contains("Finished before its script ended")
            && note.contains("Started but not finished"),
        "{note}"
    );
    let ids = shown(note);
    assert_eq!(ids.len(), 2, "{note}");
    recall_first(world, session, note).await;
    let code = format!(
        "r = recall({:?})\nprint(\"part\", r[\"output\"].strip(), r[\"truncated\"], r[\"reason\"])",
        ids[1]
    );
    let told = world.script(session, &code).await;
    assert!(told.contains("part begun True interrupted"), "{told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn results_are_recalled_after_a_stop() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    world.start(&session, &half_done()).await;
    world.poll_file("running").await;
    let stopped = world.dirs.cli(&["stop", "--session", &session], "").await;
    assert_eq!(stopped.code, 0, "{stopped:?}");
    world.finished(&session, 1).await;
    half_done_is_recalled(&world, &session).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn results_are_recalled_after_a_crash() {
    let mut world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    world.start(&session, &half_done()).await;
    world.poll_file("running").await;
    world.crash().await;
    world.restart().await;
    world.finished(&session, 1).await;
    half_done_is_recalled(&world, &session).await;
}

/// Every tool's dict survives a restart, small and large, whole and cut.
#[tokio::test(flavor = "multi_thread")]
async fn a_recalled_dict_equals_the_one_the_call_returned() {
    let mut world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    std::fs::write(world.repo.join("many.txt"), "a needle here\n".repeat(900)).unwrap();
    std::fs::write(world.repo.join("odd.txt"), b"ok \xff\xfe \xe2\x82 end\n").unwrap();
    let code = r#"
results = [
    await tools.write(path="made.txt", content="one\ntwo\n"),
    await tools.edit(path="made.txt", old="two", new="three"),
    await tools.read_file(path="made.txt"),
    await tools.read_file(path="many.txt", limit=100),
    await tools.search(pattern="needle"),
    await tools.search(pattern="nothing like this"),
    await tools.find_files(),
    await tools.run_command(command="echo out; echo err >&2; exit 3"),
    await tools.run_command(command="cat odd.txt; seq 1 70000"),
    await tools.run_command(command="cat odd.txt"),
    await tools.run_command(command="true"),
]
for n, result in enumerate(results):
    store(f"result {n}", {key: value for key, value in result.items() if len(str(value)) < 200000})
print("stored", len(results))
"#;
    let told = world.script(&session, code).await;
    assert!(told.contains("stored 11"), "{told}");
    world.stop().await;
    world.restart().await;
    let compare = r#"
for n in range(11):
    kept = load(f"result {n}")
    again = recall(kept["call_id"])
    wrong = [key for key in kept if kept[key] != again[key]]
    left = [key for key in again if key not in kept]
    print("same", n, wrong, left)
"#;
    let told = world.script(&session, compare).await;
    for n in 0..11 {
        let left = if n == 8 { "['output']" } else { "[]" };
        assert!(told.contains(&format!("same {n} [] {left}\n")), "{told}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn another_session_and_an_unknown_id_are_refused() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let code = r#"print("id", (await tools.run_command(command="echo secret"))["call_id"])"#;
    let told = world.script(&session, code).await;
    let id = told.split("id ").nth(1).unwrap().split_whitespace().next();
    let id = id.unwrap();
    let other = world.session("agent").await;
    for (id, function) in [
        (id, "recall"),
        (id.split('-').next().unwrap(), "recall"),
        (id, "read_output"),
        ("00000000-0000-4000-8000-000000000000", "recall"),
    ] {
        let told = world.script(&other, &format!("{function}({id:?})")).await;
        assert!(told.contains("no call of this conversation has"), "{told}");
        assert!(!told.contains("secret"), "{told}");
    }
    let told = world.script(&other, "print(\"found\", recent_calls())");
    assert!(told.await.contains("found []"));
}

fn remove_blobs(directory: &Path) -> usize {
    let mut removed = 0;
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            removed += remove_blobs(&path);
        } else if path.components().any(|part| part.as_os_str() == "blobs") {
            std::fs::remove_file(path).unwrap();
            removed += 1;
        }
    }
    removed
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_whose_blob_is_gone_says_so() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    std::fs::write(world.repo.join("many.txt"), "needle\n".repeat(900)).unwrap();
    let code = "r = await tools.search(pattern=\"needle\")\nprint(\"id\", r[\"call_id\"])";
    let told = world.script(&session, code).await;
    let id = told.split("id ").nth(1).unwrap().split_whitespace().next();
    let recall = format!(
        "print(\"matches\", len(recall({:?})[\"matches\"]))",
        id.unwrap()
    );
    let told = world.script(&session, &recall).await;
    assert!(told.contains("matches 200"), "{told}");
    assert!(remove_blobs(&world.dirs.data()) > 0);
    let told = world.script(&session, &recall).await;
    assert!(
        told.contains("the stored result of this call is missing or damaged"),
        "{told}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recalled_result_counts_what_ran_since() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    world.model.script(&format!(
        "r = await tools.run_command(command=\"{COMMAND}\")\nstore(\"id\", r[\"call_id\"])"
    ));
    world
        .model
        .script("print(\"fresh\", recall(load(\"id\"))[\"size\"])");
    world.turn(&session).await;
    let told = world.model.last_result();
    assert!(
        told.contains("fresh ") && !told.contains("[recalled"),
        "{told}"
    );
    world.model.script(
        "await tools.read_file(path=\"README\")\nawait tools.write(path=\"made\", content=\"x\")",
    );
    world.model.script("recall(load(\"id\"))[\"size\"]");
    world.turn(&session).await;
    let told = world.model.last_result();
    assert!(
        told.contains(" old; 1 edit or command ran since]"),
        "{told}"
    );
    let next = "recall(recent_calls(tool=\"write\")[0][\"call_id\"])[\"added\"]";
    let told = world.script(&session, next).await;
    let stale = " old; from an earlier turn, files may have changed since]";
    assert!(told.contains(stale), "{told}");
}

/// The mode changed, so the command cannot be called any more, but its result is there.
#[tokio::test(flavor = "multi_thread")]
async fn a_mode_that_forbids_a_tool_still_recalls_its_results() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let code = format!("await tools.run_command(command=\"{COMMAND}\")\nNone");
    let told = world.script(&session, &code).await;
    let id = shown(&told).remove(0);
    world
        .model
        .script(&format!("print(\"size\", recall({id:?})[\"size\"])"));
    world.turn_with(&session, &["--mode", "ask"]).await;
    let told = world.model.last_result();
    assert!(told.contains("size 43893"), "{told}");
}

/// The recipe the model is shown runs as it stands and shows matching lines only.
#[tokio::test(flavor = "multi_thread")]
async fn the_recipe_for_cut_output_works_as_shown() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let code = r#"
for n in range(1, 3001):
    print("error" if n % 1000 == 0 else "line", n)
"#;
    let told = world.script(&session, code).await;
    assert!(
        told.contains(" of the 3000 this script printed ("),
        "{told}"
    );
    assert!(told.contains("Do not print them all again"), "{told}");
    let recipe = told.split("for example ").nth(1).unwrap();
    let recipe = recipe.split_inclusive("[:40])").next().unwrap();
    let told = world.script(&session, recipe).await;
    assert!(
        told.contains("['error 1000', 'error 2000', 'error 3000']"),
        "{told}"
    );
}
