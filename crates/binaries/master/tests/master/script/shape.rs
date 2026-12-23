//! Data of unknown form: looked at in one script, used in the next, and described by the host.
use super::world::{Defaults, World};
use crate::tools::text;

/// Records with one odd value and secrets; each run leaves a line in `ran`.
const EXPORT: &str = r#"echo run >> ran
for n in $(seq 1 200); do
  minutes=5
  if [ "$n" = 150 ]; then minutes='"2h"'; fi
  echo "{\"id\": $n, \"minutes\": $minutes, \"password\": \"hunter2\", \"pin\": 4711, \"token\": \"sk-zqab12\"}"
done
"#;
const CALL: &str = "import json\nr = await tools.run_command(command=\"sh export.sh\")\n";

async fn world(defaults: Defaults) -> (World, String) {
    let world = World::new(defaults).await;
    std::fs::write(world.repo.join("export.sh"), EXPORT).unwrap();
    let session = world.session("agent").await;
    (world, session)
}

fn check_ran_once(world: &World) {
    assert_eq!(
        world.read("ran").lines().count(),
        1,
        "the command ran again"
    );
}

/// The second script is written from what the first printed and nothing else.
#[tokio::test(flavor = "multi_thread")]
async fn one_script_looks_at_the_data_and_the_next_uses_it() {
    let (world, session) = world(Defaults::Allow).await;
    let code = format!("{CALL}print(r[\"call_id\"], shape(r))");
    let told = world.script(&session, &code).await;
    let printed = told.split("[stdout]\n").nth(1).unwrap();
    let id = printed.split(' ').next().unwrap();
    assert!(
        printed.contains("[\"output\"] is JSON lines: 200 of 200 lines"),
        "{told}"
    );
    assert!(
        printed.contains("minutes: 199x int 5 | 1x str \"2h\""),
        "{told}"
    );
    let code = format!(
        "import json\ntotal = 0\nfor line in recall(\"{id}\")[\"output\"].splitlines():\n    minutes = json.loads(line)[\"minutes\"]\n    total += int(minutes[:-1]) * 60 if isinstance(minutes, str) else minutes\nprint(\"total\", total)"
    );
    let told = world.script(&session, &code).await;
    assert!(told.contains("total 1115"), "{told}");
    check_ran_once(&world);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_misread_result_is_described_and_recalled() {
    for (code, mark) in [
        (
            "print(sum([json.loads(line)[\"minuts\"] for line in r[\"output\"].splitlines()]))",
            "KeyError",
        ),
        (
            "print([line for line in r[\"output\"].splitlines() if line.startswith(\"id\")])",
            "[]",
        ),
    ] {
        let (world, session) = world(Defaults::Allow).await;
        let told = world.script(&session, &format!("{CALL}{code}")).await;
        assert!(told.contains(mark), "{told}");
        let form = told
            .split("[form of its `output`")
            .nth(1)
            .unwrap_or_else(|| panic!("{told}"));
        assert!(
            form.contains("\n  |   minutes: 199x int | 1x str"),
            "{told}"
        );
        for secret in ["hunter", "4711", "zqab"] {
            assert!(!told.contains(secret), "{secret} in {told}");
        }
        assert_eq!(told.matches("recall(\"").count(), 1, "{told}");
        let id = told
            .split("recall(\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        let next = format!("print(\"lines\", len(recall(\"{id}\")[\"output\"].splitlines()))");
        assert!(world.script(&session, &next).await.contains("lines 200"));
        check_ran_once(&world);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_denied_script_gets_no_form() {
    let (world, session) = world(Defaults::Ask).await;
    let code = format!(
        "{CALL}try:\n    await tools.write(path=\"made\", content=\"x\")\nexcept BaseException:\n    pass\n{{}}[\"x\"]"
    );
    world.start(&session, &code).await;
    let command = text(&world.approval(&session).await, &["approval"]);
    let approved = world.dirs.cli(&["approve", &session, &command], "").await;
    assert_eq!(approved.code, 0, "{approved:?}");
    let write = world
        .poll("the second approval", async || {
            let approval = world.approval(&session).await;
            (approval["tool"] == "write").then(|| text(&approval, &["approval"]))
        })
        .await;
    let denied = world.dirs.cli(&["deny", &session, &write], "").await;
    assert_eq!(denied.code, 0, "{denied:?}");
    world.finished(&session, 1).await;
    let told = world.model.last_result();
    assert!(
        told.contains("[kept: ") && !told.contains("[form of"),
        "{told}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_script_gets_no_form() {
    let (world, session) = world(Defaults::Allow).await;
    let code = format!("{CALL}await tools.run_command(command=\"touch running; sleep 60\")");
    world.start(&session, &code).await;
    world.poll_file("running").await;
    let stopped = world.dirs.cli(&["stop", "--session", &session], "").await;
    assert_eq!(stopped.code, 0, "{stopped:?}");
    world.finished(&session, 1).await;
    world.script(&session, "print(\"next\")").await;
    let request = world.model.last_request().to_string();
    assert!(
        request.contains("sh export.sh") && !request.contains("[form of its"),
        "{request}"
    );
}
