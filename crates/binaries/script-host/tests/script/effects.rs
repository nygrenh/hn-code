//! Which effects start, for direct, gathered, hidden and hostile call sites.
use std::time::Duration;

use agent::{CancelReason, SubCallStatus, ToolStatus};

use crate::support::{Engine, Plan, ok, run};

const STALLED: &str = "script cannot settle: an effect is not awaited where it is called; await it directly or pass it to gather";

fn writes(engine: &Engine) -> usize {
    let started = engine.started();
    started
        .iter()
        .filter(|call| call.starts_with("write "))
        .count()
}

fn plain() -> Engine {
    Engine::new(|_, _| ok("body"))
}

#[tokio::test]
async fn awaited_and_gathered_writes_start_in_order() {
    for (code, count) in [
        ("await tools.write(path='a', content='1')", 1),
        (
            "import asyncio\nawait asyncio.gather(tools.write(path='a', content='1'), tools.write(path='b', content='2'))",
            2,
        ),
        (
            "import asyncio\nawait asyncio.gather(*[tools.write(path=p, content='1') for p in ['a', 'b', 'c']])",
            3,
        ),
        (
            "import asyncio\nawait asyncio.gather(*[tools.write(path='a', content='1'), tools.read_file(path='b')])",
            1,
        ),
        // The awaiting coroutine cannot skip its own await.
        (
            "import asyncio\nasync def f(p):\n    await tools.write(path=p, content='1')\nawait asyncio.gather(f('a'), f('b'))",
            2,
        ),
        (
            "import asyncio\nasync def f():\n    return await tools.write(path='a', content='1')\nt = asyncio.create_task(f())\nr = await tools.read_file(path='b')\nawait t",
            1,
        ),
        (
            "import asyncio\nfor batch in [['a'], ['b', 'c']]:\n    await asyncio.gather(*[tools.write(path=p, content='1') for p in batch])",
            3,
        ),
    ] {
        let engine = plain();
        let outcome = run(&engine, code).await;
        assert_eq!(
            outcome.status(),
            &ToolStatus::Ok,
            "{code}\n{}",
            outcome.summary()
        );
        assert_eq!(writes(&engine), count, "{code}");
        assert_eq!(outcome.script_report().unwrap().unreleased_effects(), 0);
    }
    let engine = plain();
    run(&engine, "import asyncio\nawait asyncio.gather(*[tools.write(path=p, content='1') for p in ['c', 'a', 'b']])").await;
    let paths = engine
        .started()
        .iter()
        .map(|call| {
            call.find("\"path\":\"")
                .map(|at| call[at + 8..=at + 8].to_owned())
                .unwrap()
        })
        .collect::<String>();
    assert_eq!(paths, "cab");
}

/// Every script holds one write that the script does not prove it awaits.
#[tokio::test]
async fn effects_that_are_not_the_awaited_value_never_start() {
    const W: &str = "tools.write(path='w', content='1')";
    const R: &str = "tools.read_file(path='r')";
    for template in [
        // The awaited value is the read; the write is only inside the range.
        "await [W, R][1]",
        "import asyncio\nawait asyncio.gather([W, R][1])",
        "await (R if True else W)\nx = W",
        "import asyncio\nawait asyncio.gather((W, R)[1])",
        "import asyncio\nawait asyncio.gather(*[R for _ in [W]])",
        "import asyncio\ndef keep(n, call):\n    return n == 1\nawait asyncio.gather(*[R for n in [1] if keep(n, W)])",
        "import asyncio\nawait asyncio.gather(*[[W, R][1] for _ in [1]])",
        "import asyncio\nawait asyncio.gather(*[W, R][1:])",
        "import asyncio\nawait asyncio.gather((x := W, R)[1])",
        "import asyncio\nasync def pick(a, b):\n    return await b\nawait asyncio.gather(pick(W, R))",
        "import asyncio\nawait asyncio.gather((lambda a, b: b)(W, R))",
        // Never awaited at all.
        "x = W\nawait R",
        "import asyncio\nt = asyncio.gather(W)\nawait R",
        // Rebinding makes the gather unknown.
        "import asyncio\nclass Fake:\n    def gather(self, a, b):\n        return b\nasyncio = Fake()\nawait asyncio.gather(W, R)",
        "from asyncio import gather\ndef gather(a, b):\n    return b\nawait gather(W, R)",
        "import asyncio\nclass Fake:\n    def gather(self, a, b):\n        return b\nasync def f(asyncio):\n    await asyncio.gather(W, R)\nawait f(Fake())",
        "import asyncio\nclass Fake:\n    def gather(self, a, b):\n        return b\nfor asyncio in [Fake()]:\n    await asyncio.gather(W, R)",
    ] {
        let code = template.replace('W', W).replace('R', R);
        let engine = plain();
        let outcome = run(&engine, &code).await;
        assert_eq!(writes(&engine), 0, "{code}\n{}", outcome.summary());
        // The script really ran past the write.
        assert_eq!(engine.started().len(), 1, "{code}\n{}", outcome.summary());
    }
}

#[tokio::test]
async fn a_script_that_waits_for_a_held_effect_is_told_why() {
    for code in [
        "c = tools.write(path='w', content='1')\nawait c",
        "import asyncio\nt = asyncio.create_task(tools.write(path='w', content='1'))\nawait t",
        "import asyncio\nc = [tools.write(path=p, content='1') for p in ['a', 'b']]\nawait asyncio.gather(*c)",
    ] {
        let engine = plain();
        let outcome = run(&engine, code).await;
        assert_eq!(writes(&engine), 0, "{code}");
        assert!(
            matches!(outcome.status(), ToolStatus::Error { .. }),
            "{code}\n{outcome:?}"
        );
        assert!(
            outcome.summary().starts_with(STALLED),
            "{code}\n{}",
            outcome.summary()
        );
        let report = outcome.script_report().unwrap();
        assert!(report.unreleased_effects() > 0);
        assert_eq!(report.unreleased_first_names()[0], "write");
        assert_eq!(
            *engine.cancelled.lock().unwrap(),
            Some(CancelReason::ScriptFailed)
        );
    }
}

/// A gather whose arguments fail half way leaves a write behind; running the same
/// line again must not start it.
#[tokio::test]
async fn an_abandoned_gather_leaves_nothing_for_its_next_run() {
    let engine = plain();
    let code = "import asyncio\n\nasync def f(n):\n    await asyncio.gather(tools.write(path=str(n), content='1'), tools.read_file(path=['r'][n]))\n\ntry:\n    await f(1)\nexcept IndexError:\n    pass\nawait f(0)\n";
    let outcome = run(&engine, code).await;
    assert_eq!(writes(&engine), 0, "{}", outcome.summary());
    assert!(
        outcome.summary().starts_with(STALLED),
        "{}",
        outcome.summary()
    );
}

#[tokio::test]
async fn dynamic_code_cannot_start_an_effect() {
    for code in [
        "getattr(tools, 'write')(path='w', content='1')\nawait tools.read_file(path='r')",
        "eval(\"tools.write(path='w', content='1')\")\nawait tools.read_file(path='r')",
        "f = tools.write\nawait [f(path='w', content='1'), tools.read_file(path='r')][1]",
    ] {
        let engine = plain();
        let outcome = run(&engine, code).await;
        assert_eq!(writes(&engine), 0, "{code}\n{}", outcome.summary());
        // The script really ran past the write.
        assert_eq!(engine.started().len(), 1, "{code}\n{}", outcome.summary());
    }
}

#[tokio::test]
async fn reads_overlap_and_unordered_results_reach_the_right_caller() {
    let engine = Engine::new(|_, args| {
        let slow = args.contains("slow");
        let delay = Duration::from_millis(if slow { 300 } else { 0 });
        Plan::Ok(args.to_owned(), delay)
    });
    let code = "import asyncio\nr = await asyncio.gather(*[tools.read_file(path=p) for p in ['slow', 'b', 'c']])\n['slow' in r[0]['text'], 'b' in r[1]['text'], 'c' in r[2]['text']]";
    let outcome = run(&engine, code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(engine.printed(), "Result:\n[true,true,true]");
    assert_eq!(engine.started().len(), 3);
}

#[tokio::test]
async fn a_read_nobody_awaits_is_cancelled_and_reported() {
    let engine = Engine::new(|_, _| Plan::Hang);
    let outcome = run(&engine, "t = tools.read_file(path='r')\nprint('done')").await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    let report = outcome.script_report().unwrap();
    assert_eq!((report.undelivered(), report.unconsumed_reads()), (1, 1));
    assert_eq!(
        *engine.cancelled.lock().unwrap(),
        Some(CancelReason::ScriptEnded)
    );
}

#[tokio::test]
async fn refusals_end_the_script_and_no_handler_sees_them() {
    for status in [
        SubCallStatus::Denied,
        SubCallStatus::NotPermitted,
        SubCallStatus::ApprovalTimedOut,
        SubCallStatus::TimedOut,
    ] {
        let engine = Engine::new(move |name, _| {
            if name == "write" {
                Plan::End(status)
            } else {
                ok("body")
            }
        });
        let code = "try:\n    await tools.write(path='w', content='1')\nexcept BaseException:\n    print('caught')\nfinally:\n    print('finally')\nawait tools.edit(path='a', old='1', new='2')";
        let outcome = run(&engine, code).await;
        assert_eq!(engine.started().len(), 1, "{status:?}");
        assert_eq!(engine.printed(), "", "{status:?}");
        let timed_out = status == SubCallStatus::TimedOut;
        assert_eq!(
            outcome.status() == &ToolStatus::TimedOut,
            timed_out,
            "{outcome:?}"
        );
        assert_eq!(outcome.summary().starts_with("PermissionError"), !timed_out);
    }
}

#[tokio::test]
async fn ordinary_failures_are_catchable() {
    for plan in [
        Plan::End(SubCallStatus::Error),
        Plan::End(SubCallStatus::WorkspaceBusy),
        Plan::Refuse(agent::ErrorKind::InvalidRequest),
    ] {
        let engine = Engine::new(move |_, _| plan.clone());
        let code = "try:\n    await tools.write(path='w', content='1')\nexcept RuntimeError as e:\n    print('caught', e)";
        let outcome = run(&engine, code).await;
        assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
        assert!(
            engine.printed().starts_with("caught write"),
            "{}",
            engine.printed()
        );
    }
}

#[tokio::test]
async fn many_calls_have_no_count_limit() {
    let engine = plain();
    let code = "import asyncio\nfor _ in range(12):\n    await asyncio.gather(*[tools.read_file(path=str(n)) for n in range(100)])";
    let outcome = run(&engine, code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(engine.started().len(), 1200);
}

#[tokio::test]
async fn supported_concurrency_idioms_finish() {
    for (code, printed) in [
        (
            "import asyncio\nasync def main():\n    r = await tools.read_file(path='a')\n    print(r['text'])\nasyncio.run(main())",
            "body\n",
        ),
        (
            "import asyncio\nt = asyncio.create_task(tools.read_file(path='a'))\nprint((await t)['text'])",
            "body\n",
        ),
        (
            "print([(await tools.read_file(path=p))['text'] for p in ['a', 'b']])",
            "['body', 'body']\n",
        ),
        (
            "r = tools.read_file(path='a')\nw = await tools.write(path='b', content='1')\nprint((await r)['text'])",
            "body\n",
        ),
        (
            "s = 'äö😀'; r = await tools.read_file(path=s); print(s, r['text'])",
            "äö😀 body\n",
        ),
        (
            "# options: {\"timeout_ms\": 1000}\r\nif True:\r\n\tawait tools.write(path='é', content='1')\r\n\tprint('ok')\r\n",
            "ok\n",
        ),
    ] {
        let engine = plain();
        let outcome = run(&engine, code).await;
        assert_eq!(
            outcome.status(),
            &ToolStatus::Ok,
            "{code}\n{}",
            outcome.summary()
        );
        assert_eq!(engine.printed(), printed, "{code}");
    }
}

/// A failed read raises at the gather while the started write still finishes and is counted.
#[tokio::test]
async fn a_failing_sibling_keeps_started_effects_and_printed_text() {
    let engine = Engine::new(|name, _| match name {
        "write" => Plan::Hang,
        _ => Plan::End(SubCallStatus::Error),
    });
    let code = "import asyncio\nprint('before')\nawait asyncio.gather(tools.write(path='w', content='1'), tools.read_file(path='r'))\nawait tools.write(path='later', content='1')";
    let outcome = run(&engine, code).await;
    assert!(
        outcome.summary().starts_with("script.py:3:"),
        "{}",
        outcome.summary()
    );
    assert!(outcome.summary().contains("read_file failed: because"));
    assert_eq!(engine.printed(), "before\n");
    assert_eq!(writes(&engine), 1);
    assert_eq!(outcome.script_report().unwrap().undelivered(), 1);
}
