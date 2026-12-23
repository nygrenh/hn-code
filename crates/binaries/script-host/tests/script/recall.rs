//! Recalling earlier results, finding their ids, and what the model is told about both.
use agent::{
    CallState, KeptResult, OutputCapture, OutputKind, ScriptResult, SubCallStatus, ToolStatus,
    Truncation,
};

use crate::{
    shapes,
    support::{Engine, Plan, child, ok, row, run},
};

/// Puts one earlier call into `engine`.
fn keep(engine: &Engine, ordinal: u32, tool: &str, result: Option<ScriptResult>, text: &str) {
    let id = child(ordinal);
    engine
        .outputs
        .lock()
        .unwrap()
        .insert(*id.as_bytes(), text.as_bytes().to_vec());
    let kept = KeptResult {
        result,
        capture: Some(OutputCapture::complete(text.len() as u64)),
        summary: "said".to_owned(),
    };
    engine.calls.lock().unwrap().push((row(id, tool), kept));
}

fn edit_row(engine: &Engine, change: impl FnOnce(&mut agent::CallRow)) {
    change(&mut engine.calls.lock().unwrap()[0].0);
}

const CATCH: &str = "def tried(f, *args, **options):\n    try:\n        return f(*args, **options)\n    except (RuntimeError, ValueError, TypeError) as e:\n        return str(e)\n";

async fn printed(engine: &Engine, code: &str) -> (String, String) {
    engine.output.lock().unwrap().clear();
    let outcome = run(engine, &format!("{CATCH}{code}")).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    (engine.printed(), outcome.summary().to_owned())
}

/// The dict of a call and the recalled dict of the same call are equal, field by field.
#[tokio::test]
async fn every_tool_recalls_the_dict_its_call_returned() {
    for tool in tools_workspace::WorkspaceTools::tools().unwrap().iter() {
        let tool = tool.descriptor();
        let name = tool.name().as_str();
        let args = shapes::args(name);
        for whole in [true, false] {
            let shaped = if whole {
                shapes::whole(name, "{}", "the text é")
            } else {
                shapes::cut(name, "{}", "match_limit")
            };
            let mut fields = ScriptResult::new(shaped.truncation());
            if let Some(reason) = shaped.reason() {
                fields = fields.with_reason(reason).unwrap();
            }
            for (name, value) in shaped.fields() {
                fields = fields.with_field(name.clone(), value.clone()).unwrap();
            }
            let text = match shaped.body() {
                Some(agent::ResultBody::Text(text)) => text.clone(),
                _ => String::new(),
            };
            let engine = Engine::new(move |_, _| Plan::Data(shaped.clone()));
            keep(&engine, 0, name, Some(fields), &text);
            let code = format!(
                "import json\nfirst = await tools.{name}({args})\nagain = recall('{id}')\nprint(first == again, list(first) == list(again), json.dumps(first) == json.dumps(again))",
                id = child(0)
            );
            let (out, _) = printed(&engine, &code).await;
            assert_eq!(out, "True True True\n", "{name} whole={whole}");
            assert!(matches!(
                tool.output(),
                OutputKind::Process | OutputKind::Text | OutputKind::Diff
            ));
        }
    }
}

#[tokio::test]
async fn an_id_may_be_shortened_but_not_ambiguous_or_unknown() {
    let engine = Engine::new(|_, _| ok(""));
    let whole = |text: &str| shapes::whole("run_command", "{}", text);
    keep(&engine, 0x1234_5678, "run_command", Some(whole("a")), "a");
    keep(&engine, 0x1234_9999, "run_command", Some(whole("b")), "b");
    let code = "print(recall('12345678')['output'], recall('12349')['output'])\nprint(tried(recall, '1234'))\nprint(tried(recall, 'abcd'))\nprint(tried(recall, 'nope'))\nprint(tried(recall, '12'))\nprint(tried(read_output, '1234'))\nprint(read_output('12345678')['text'])";
    let (out, _) = printed(&engine, code).await;
    let ambiguous = format!(
        "several calls start with 1234: {} (run_command make), {} (run_command make); use a whole id",
        child(0x1234_5678),
        child(0x1234_9999)
    );
    let hint = "is not a call id or the start of one; recent_calls() lists them";
    assert_eq!(
        out,
        format!(
            "a b\n{ambiguous}\nno call of this conversation has an id that starts with abcd\n`nope` {hint}\n`12` {hint}\n{ambiguous}\na\n"
        )
    );
}

#[tokio::test]
async fn a_call_without_a_whole_result_says_so() {
    let cases = [
        (
            CallState::Running,
            true,
            "call 00000000 has not ended: it is running",
        ),
        (
            CallState::Ended(SubCallStatus::Denied),
            false,
            "run_command never ran (denied): said",
        ),
        (
            CallState::Ended(SubCallStatus::Error),
            true,
            "run_command failed: said",
        ),
        (
            CallState::Ended(SubCallStatus::Interrupted),
            true,
            "('part', True, 'interrupted', None)",
        ),
        (
            CallState::Ended(SubCallStatus::TimedOut),
            true,
            "('part', True, 'timed_out', None)",
        ),
    ];
    for (state, started, want) in cases {
        let engine = Engine::new(|_, _| ok(""));
        keep(&engine, 0, "run_command", None, "part");
        edit_row(&engine, |row| {
            row.state = state;
            row.started = started;
        });
        let code = "def show(id):\n    r = recall(id)\n    return r['output'], r['truncated'], r['reason'], r['exit_code']\nprint(tried(show, '00000000'))";
        let (out, _) = printed(&engine, code).await;
        assert_eq!(out.trim_end(), want);
    }
}

#[tokio::test]
async fn a_script_recalls_as_its_printed_text() {
    let engine = Engine::new(|_, _| ok(""));
    keep(&engine, 0, "run_script", None, "one\ntwo\n");
    let code = "r = recall('00000000')\nprint(r)";
    let (out, _) = printed(&engine, code).await;
    let id = child(0);
    assert_eq!(
        out,
        format!(
            "{{'call_id': '{id}', 'truncated': False, 'reason': None, 'text': 'one\\ntwo\\n'}}\n"
        )
    );
}

#[tokio::test]
async fn only_a_result_that_may_be_stale_is_warned_about() {
    for (this_turn, changes, line) in [
        (true, 0, None),
        (
            true,
            2,
            Some("\n[recalled 00000000: 4 min old; 2 edits or commands ran since]"),
        ),
        (
            false,
            0,
            Some(
                "\n[recalled 00000000: 4 min old; from an earlier turn, files may have changed since]",
            ),
        ),
    ] {
        let engine = Engine::new(|_, _| ok(""));
        let whole = shapes::whole("run_command", "{}", "a");
        keep(&engine, 0, "run_command", Some(whole), "a");
        edit_row(&engine, |row| {
            row.this_turn = this_turn;
            row.changes_since = changes;
        });
        let code = "print(recall('00000000')['output'], recall('00000000')['size'])";
        let (_, summary) = printed(&engine, code).await;
        assert_eq!(
            summary,
            format!("script finished{}", line.unwrap_or_default())
        );
    }
}

#[tokio::test]
async fn recent_calls_filters_and_refuses_what_cannot_match() {
    let engine = Engine::new(|_, _| ok(""));
    keep(&engine, 1, "run_command", None, "a");
    keep(&engine, 2, "read_file", None, "b");
    let code = r#"
for call in recent_calls(limit=2):
    print(call["tool"], call["subject"], call["status"], call["exit_code"], call["size"], call["age_s"], call["changes_since"])
print(len(recent_calls(tool="read_file")), len(recent_calls(contains="nothing")))
print(tried(recent_calls, limit=0))
print(tried(recent_calls, tool="grep"))
print(tried(recent_calls, tool="run_script", contains="x"))
print(tried(recent_calls, script_id="00000001"))
"#;
    let (out, _) = printed(&engine, code).await;
    assert_eq!(
        out,
        "run_command make ok 0 5 250 0\nread_file make ok 0 5 250 0\n1 0\n\
         limit must be an integer from 1 to 100\nthere is no tool `grep`\n\
         contains does not search scripts; leave it out\n\
         00000001 is a call of run_command, not a script\n"
    );
}

#[tokio::test]
async fn the_type_check_knows_the_new_functions() {
    let engine = Engine::new(|_, _| ok(""));
    for code in [
        "recall(5)",
        "recall()",
        "recall('00000000', offset=1)",
        "recent_calls('run_command')",
        "recent_calls(kind='calls')",
        "recent_calls(limit='5')",
        "recent_calls()[0]['turn_id']",
        "read_output('00000000', kind='calls')",
        "read_output('00000000')['captured_bytes']",
    ] {
        let outcome = run(&engine, code).await;
        assert_ne!(outcome.status(), &ToolStatus::Ok, "{code}");
        assert!(
            outcome.summary().contains("script.py:1:") || outcome.summary().contains("line 1"),
            "{code}: {}",
            outcome.summary()
        );
    }
}

/// Every costly result the model did not see is named, and nothing that it did see.
#[tokio::test]
async fn unseen_results_are_named_with_the_way_to_recall_them() {
    let engine = || {
        Engine::new(|name, args| match name {
            "run_command" if args.contains("small") => ok("small output"),
            _ => ok(&"line of output\n".repeat(500)),
        })
    };
    let notes = |summary: &str| -> Vec<String> {
        summary
            .lines()
            .filter(|line| line.contains("kept"))
            .map(str::to_owned)
            .collect()
    };
    let one = "[kept: run_command \"cargo test\", 7 KB, exit 0: recall(\"00000000\")]";
    let command = "r = await tools.run_command(command='cargo test')\n";
    for (code, want) in [
        // The filter printed nothing, or not all of it.
        (command.to_owned(), vec![one]),
        (format!("{command}print(r['output'][:100])"), vec![one]),
        // A small result printed whole, or one that only a filter saw.
        (
            "r = await tools.run_command(command='small')\nprint(r['output'])".to_owned(),
            vec![],
        ),
        (
            "r = await tools.run_command(command='small')\nprint(len(r['output']))".to_owned(),
            vec![],
        ),
        (
            "r = await tools.run_command(command='small')".to_owned(),
            vec!["[kept: run_command \"small\", 12 B, exit 0: recall(\"00000000\")]"],
        ),
        // Reads are cheap to repeat.
        ("r = await tools.read_file(path='a')".to_owned(), vec![]),
    ] {
        let outcome = run(&engine(), &code).await;
        assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
        assert_eq!(notes(outcome.summary()), want, "{code}");
    }
    let code = "import asyncio\nrs = await asyncio.gather(*[tools.run_command(command=f'job {n}') for n in range(6)])\nprint(len(rs))";
    let outcome = run(&engine(), code).await;
    let lines = notes(outcome.summary());
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert_eq!(lines[3], "[kept: 3 more, which recent_calls() lists]");
}

#[tokio::test]
async fn a_failed_script_names_its_finished_calls_even_after_a_long_error() {
    let engine = Engine::new(|_, _| ok("small"));
    let code = "await tools.run_command(command='deploy')\nawait tools.write(path='a', content='b')\nraise ValueError('x' * 20000)";
    let outcome = run(&engine, code).await;
    let summary = outcome.summary();
    assert!(summary.len() <= agent::MAX_TOOL_SUMMARY_BYTES);
    assert!(
        summary.contains("[kept: run_command \"deploy\", 5 B, exit 0: recall(\"00000000\")]"),
        "{summary}"
    );
    assert!(
        summary.contains("[kept: write \"a\", ") && summary.ends_with("recall(\"00000001\")]"),
        "{summary}"
    );
}

#[tokio::test]
async fn a_result_over_the_text_bound_recalls_as_truncated() {
    let engine = Engine::new(|_, _| ok(""));
    let whole = ScriptResult::new(Truncation::Complete);
    keep(&engine, 0, "run_script", Some(whole), &"x".repeat(9 << 20));
    let code = "r = recall('00000000')\nprint(len(r['text']), r['truncated'], r['reason'])";
    let (out, _) = printed(&engine, code).await;
    assert_eq!(out, "8388608 True text_limit\n");
}
