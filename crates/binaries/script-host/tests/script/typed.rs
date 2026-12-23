//! Typed results and handled failures, through the real helper.
use std::time::Duration;

use agent::{FieldValue, ScriptResult, SubCallStatus, ToolStatus, Truncation};

use crate::{
    shapes::{records, text},
    support::{Engine, Plan, ok, run},
};

/// A search result with `count` matches in as many files.
fn many(count: i64) -> ScriptResult {
    let path = |n| text(&format!("dir/file{n}.rs"));
    let int = FieldValue::Int;
    let matches = (0..count).map(|n| vec![path(n), int(n + 1), text("let x = 1;")]);
    let counts = (0..count).map(|n| vec![path(n), int(1)]);
    [
        ("matches", records(&["path", "line", "text"], matches)),
        ("total", int(count)),
        ("counts", records(&["path", "count"], counts)),
        ("skipped", int(0)),
        ("cut_lines", int(0)),
    ]
    .into_iter()
    .try_fold(
        ScriptResult::new(Truncation::Complete),
        |result, (name, value)| result.with_field(name, value),
    )
    .unwrap()
}

#[tokio::test]
async fn scripts_work_on_records_directly() {
    let engine = Engine::new(|name, _| {
        if name == "search" {
            Plan::Data(many(3))
        } else {
            ok("a\n")
        }
    });
    let code = "import asyncio\nfound = await tools.search(pattern='x')\nprint(found['total'], found['matches'][2])\nfiles = await asyncio.gather(*[tools.read_file(path=c['path']) for c in found['counts']])\nprint([f['path'] for f in files], files[0]['reason'])\ndone = await tools.edit(path='a', old='b', new='c')\nprint(done['changes'][0]['line'], 'text' in done)";
    let outcome = run(&engine, code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(
        engine.printed(),
        "3 {'path': 'dir/file2.rs', 'line': 3, 'text': 'let x = 1;'}\n\
         ['dir/file0.rs', 'dir/file1.rs', 'dir/file2.rs'] None\n1 False\n"
    );
}

/// The values are where the declared types say, for both ways to take a gather apart.
#[tokio::test]
async fn different_tools_in_one_gather_keep_their_own_results() {
    let engine = Engine::new(|name, _| {
        if name == "search" {
            Plan::Data(many(2))
        } else {
            ok("a\n")
        }
    });
    let code = "import asyncio\nfile, found = await asyncio.gather(tools.read_file(path='a'), tools.search(pattern='x'))\nprint(file['text'].strip(), found['total'])\nr = await asyncio.gather(tools.search(pattern='x'), tools.read_file(path='a'), tools.find_files())\nprint(r[0]['total'], r[1]['path'], len(r), [len(x) > 3 for x in r[:2]])\nfirst, *rest = r\nprint(first['total'], len(rest))";
    let outcome = run(&engine, code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(engine.printed(), "a 2\n2 a 3 [True, True]\n2 2\n");
}

/// The largest lists a result can have reach the script, several at once.
#[tokio::test]
async fn full_lists_reach_the_script() {
    let engine = Engine::new(|_, _| Plan::Data(many(5000)));
    let code = "import asyncio\nall = await asyncio.gather(*[tools.search(pattern=str(n)) for n in range(4)])\nprint([(len(r['matches']), len(r['counts']), r['total']) for r in all], all[3]['matches'][-1]['line'])";
    let outcome = run(&engine, code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    let each = ["(5000, 5000, 5000)"; 4].join(", ");
    assert_eq!(engine.printed(), format!("[{each}] 5000\n"));
}

#[tokio::test]
async fn a_result_of_another_shape_is_a_catchable_error() {
    let engine = Engine::new(|_, _| {
        let result = ScriptResult::new(Truncation::Complete);
        Plan::Data(result.with_field("files", FieldValue::Int(1)).unwrap())
    });
    let code = "try:\n    await tools.find_files()\nexcept RuntimeError as e:\n    print(e)";
    let outcome = run(&engine, code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    let printed = engine.printed();
    assert!(
        printed.contains("find_files ran, but its result cannot be loaded"),
        "{printed}"
    );
}

fn failing(name: &str, args: &str) -> Plan {
    match name {
        "read_file" if args.contains("gone") => Plan::End(SubCallStatus::Error),
        "read_file" if args.contains("slow") => Plan::Ok(String::new(), Duration::from_millis(300)),
        _ => ok("body"),
    }
}

const TRY: &str = "import asyncio\nasync def read(path):\n    try:\n        return await tools.read_file(path=path)\n    except RuntimeError as e:\n        print('skipped', path)\n        return None\n";

#[tokio::test]
async fn failures_a_script_handled_are_named_with_subject_and_reason() {
    let marker = "failed and the script went on";
    for (rest, expected) in [
        (
            "files = await asyncio.gather(*[read(p) for p in ['a.rs', 'gone.rs', 'b.rs']])\nprint(len([f for f in files if f]))",
            Some("1 call failed and the script went on: read_file gone.rs (because)"),
        ),
        (
            "await asyncio.gather(*[read(f'gone{n}.rs') for n in range(6)])\nNone",
            Some(
                "6 calls failed and the script went on: read_file gone0.rs (because); read_file gone1.rs (because); read_file gone2.rs (because); read_file gone3.rs (because); 2 more",
            ),
        ),
        ("await read('a.rs')\nNone", None),
    ] {
        let engine = Engine::new(failing);
        let outcome = run(&engine, &format!("{TRY}{rest}")).await;
        assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
        let line = outcome.summary().lines().find(|line| line.contains(marker));
        assert_eq!(line, expected, "{rest}");
    }
}

/// The default: a failed call stops the script, also inside gather, and is not called handled.
#[tokio::test]
async fn an_unhandled_failure_still_stops_the_script() {
    for code in [
        "await tools.read_file(path='gone.rs')\nawait tools.write(path='w', content='x')",
        "import asyncio\nawait asyncio.gather(*[tools.read_file(path=p) for p in ['a.rs', 'gone.rs', 'gone2.rs']])\nawait tools.write(path='w', content='x')",
        "import asyncio\nawait asyncio.gather(*[tools.read_file(path=p) for p in ['slow.rs', 'gone.rs']])\nNone",
    ] {
        let engine = Engine::new(failing);
        let outcome = run(&engine, code).await;
        assert!(matches!(outcome.status(), ToolStatus::Error { .. }));
        let summary = outcome.summary();
        assert!(summary.contains("read_file failed: because"), "{summary}");
        assert!(!summary.contains("went on"), "{summary}");
        assert!(
            !engine
                .started()
                .iter()
                .any(|call| call.starts_with("write"))
        );
    }
    let engine = Engine::new(failing);
    let code = format!("{TRY}await read('gone.rs')\nawait tools.read_file(path='gone2.rs')");
    let summary = run(&engine, &code).await.summary().to_owned();
    assert!(
        summary.contains("1 call failed and the script went on: read_file gone.rs"),
        "{summary}"
    );
}
