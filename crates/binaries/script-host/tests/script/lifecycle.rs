//! Helper processes under cancellation, loss, contention and bad binaries.
use std::{path::PathBuf, sync::Arc, time::Duration};

use agent::{
    CancelReason, DelegatedTool, OperationEnd, ScriptOptions, ToolStatus,
    re_exports::CancellationToken,
};
use tokio::time::{sleep, timeout};

use crate::support::{
    BOUND, Engine, Fixture, Plan, context, crowded, fixture, fixture_with, impatient, ok,
};

const SPIN: &str = "while True:\n    pass";
const WAIT: &str = "await tools.read_file(path='r')";

fn hanging() -> Engine {
    Engine::new(|_, _| Plan::Hang)
}

#[tokio::test]
async fn cancellation_stops_a_computing_and_a_waiting_script() {
    for code in [SPIN, WAIT] {
        let fixture = fixture();
        let engine = hanging();
        let token = CancellationToken::new();
        let run = fixture.tool.invoke(context(
            &engine,
            code,
            ScriptOptions::default(),
            token.clone(),
        ));
        let (outcome, ()) = tokio::join!(timeout(BOUND, run), async {
            sleep(Duration::from_millis(700)).await;
            token.cancel();
        });
        let outcome = outcome.unwrap().unwrap();
        assert_eq!(outcome.status(), &ToolStatus::Cancelled, "{code}");
        assert_eq!(fixture.operations.active(), 0);
        assert_eq!(fixture.operations.ended(OperationEnd::Completed), 1);
        assert_eq!(fixture.tool.available_helpers(), 2);
    }
}

#[tokio::test]
async fn a_dropped_invocation_keeps_its_permit_and_fence_until_the_helper_is_gone() {
    let mut fixture = fixture();
    let engine = hanging();
    let run = fixture.tool.invoke(context(
        &engine,
        SPIN,
        ScriptOptions::default(),
        CancellationToken::new(),
    ));
    timeout(Duration::from_millis(700), run)
        .await
        .expect_err("still running when dropped");
    assert_eq!(
        *engine.cancelled.lock().unwrap(),
        Some(CancelReason::ParentAbort)
    );
    // Nobody reaps yet, so nothing is confirmed.
    assert_eq!(fixture.operations.active(), 1);
    assert_eq!(fixture.tool.available_helpers(), 1);
    let (_, idle) = process_tree_base::TreeReaper::new();
    let worker = std::mem::replace(&mut fixture.worker, idle);
    timeout(BOUND, worker.run(std::future::ready(())))
        .await
        .unwrap();
    assert_eq!(fixture.operations.active(), 0);
    assert_eq!(fixture.operations.ended(OperationEnd::Dropped), 0);
    assert_eq!(fixture.tool.available_helpers(), 2);
}

#[tokio::test]
async fn a_third_script_waits_in_line_and_can_give_up() {
    let fixture = impatient(Duration::from_millis(300));
    let engine = Arc::new(hanging());
    let token = CancellationToken::new();
    let start = |token: &CancellationToken| {
        fixture.tool.invoke(context(
            &engine,
            WAIT,
            ScriptOptions::default(),
            token.clone(),
        ))
    };
    let (first, second) = (start(&token), start(&token));
    let checks = async {
        while fixture.tool.available_helpers() > 0 {
            sleep(Duration::from_millis(5)).await;
        }
        let busy = start(&CancellationToken::new()).await.unwrap();
        assert!(
            busy.summary().contains("no call ran, try again"),
            "{busy:?}"
        );
        let gone = CancellationToken::new();
        gone.cancel();
        assert_eq!(start(&gone).await.unwrap().status(), &ToolStatus::Cancelled);
        token.cancel();
    };
    let (first, second, ()) = timeout(BOUND, async { tokio::join!(first, second, checks) })
        .await
        .unwrap();
    assert_eq!(first.unwrap().status(), &ToolStatus::Cancelled);
    assert_eq!(second.unwrap().status(), &ToolStatus::Cancelled);
}

#[tokio::test]
async fn a_missing_or_foreign_helper_is_an_infrastructure_error() {
    for helper in ["/nonexistent/helper", "/bin/cat", "/bin/false"] {
        if !helper.contains("nonexistent") && !PathBuf::from(helper).exists() {
            continue;
        }
        let fixture = fixture_with(PathBuf::from(helper));
        let engine = hanging();
        let run = fixture.tool.invoke(context(
            &engine,
            WAIT,
            ScriptOptions::default(),
            CancellationToken::new(),
        ));
        let error = timeout(BOUND, run).await.unwrap().expect_err(helper);
        assert_eq!(error.kind(), agent::ErrorKind::Internal);
        assert!(std::error::Error::source(&error).is_some());
        assert!(engine.started().is_empty());
        // A cancel here would look like the script's own end and hide the error.
        assert_eq!(*engine.cancelled.lock().unwrap(), None, "{helper}");
        assert_eq!(fixture.tool.available_helpers(), 2, "{helper}");
    }
}

/// Scripts that wait for an answer until their token fires, all parked.
async fn parked<'a>(
    fixture: &'a Fixture,
    engines: &'a [Engine],
    token: &CancellationToken,
) -> Vec<futures_util::future::BoxFuture<'a, ToolStatus>> {
    let mut scripts = Vec::new();
    for engine in engines {
        let context = context(engine, WAIT, ScriptOptions::default(), token.clone());
        let mut script = Box::pin(async move {
            let outcome = fixture.tool.invoke(context).await.unwrap();
            outcome.status().clone()
        });
        let asks = async {
            while engine.started().is_empty() || fixture.tool.available_helpers() < 2 {
                sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::select! {
            status = &mut script => panic!("ended early: {status:?}"),
            () = asks => {}
        }
        scripts.push(script as _);
    }
    scripts
}

fn asking(count: usize) -> Vec<Engine> {
    let engine = |_| hanging().parking();
    (0..count).map(engine).collect()
}

#[tokio::test]
async fn waiting_scripts_leave_both_helpers_to_others_and_get_one_back() {
    let fixture = impatient(Duration::from_secs(20));
    let engines = asking(3);
    let token = CancellationToken::new();
    let waiting = parked(&fixture, &engines, &token).await;
    assert_eq!(fixture.operations.active(), 3, "their helpers stay open");

    // Two others compute at the same time, so an answered script stands in line.
    let answered =
        Engine::new(|_, _| Plan::Ok("x".to_owned(), Duration::from_millis(500))).parking();
    let spins = [hanging(), hanging()];
    let spinning = CancellationToken::new();
    let start = |engine, code, token: &CancellationToken| {
        fixture.tool.invoke(context(
            engine,
            code,
            ScriptOptions::default(),
            token.clone(),
        ))
    };
    let goes_on = start(
        &answered,
        "await tools.read_file(path='r')\nprint('on')",
        &token,
    );
    let others = async {
        while answered.started().is_empty() || fixture.tool.available_helpers() < 2 {
            sleep(Duration::from_millis(5)).await;
        }
        let stopped = async {
            while fixture.tool.available_helpers() > 0 {
                sleep(Duration::from_millis(5)).await;
            }
            sleep(Duration::from_secs(1)).await;
            assert_eq!(answered.printed(), "", "no helper is free for it");
            spinning.cancel();
        };
        let (one, two, ()) = tokio::join!(
            start(&spins[0], SPIN, &spinning),
            start(&spins[1], SPIN, &spinning),
            stopped
        );
        assert!(one.is_ok() && two.is_ok());
    };
    let (outcome, ()) = timeout(BOUND, async { tokio::join!(goes_on, others) })
        .await
        .unwrap();
    assert_eq!(outcome.unwrap().status(), &ToolStatus::Ok);
    assert_eq!(answered.printed().trim(), "on");

    token.cancel();
    let ends = timeout(BOUND, futures_util::future::join_all(waiting));
    assert_eq!(ends.await.unwrap(), vec![ToolStatus::Cancelled; 3]);
    assert_eq!(fixture.operations.active(), 0);
    assert_eq!(fixture.tool.available_helpers(), 2);
}

#[tokio::test]
async fn one_script_more_than_may_be_open_is_refused_at_once() {
    let fixture = crowded(2);
    let engines = asking(2);
    let token = CancellationToken::new();
    let waiting = parked(&fixture, &engines, &token).await;
    let run = |engine| {
        let options = ScriptOptions::default();
        fixture.tool.invoke(context(
            engine,
            "print('hi')",
            options,
            CancellationToken::new(),
        ))
    };
    let engine = Engine::new(|_, _| ok(""));
    let refused = timeout(Duration::from_secs(5), run(&engine))
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(refused.status(), ToolStatus::Error { .. }));
    assert!(
        refused.summary().contains("2 scripts are already open"),
        "{refused:?}"
    );
    token.cancel();
    timeout(BOUND, futures_util::future::join_all(waiting))
        .await
        .unwrap();
    let outcome = timeout(BOUND, run(&engine)).await.unwrap().unwrap();
    assert_eq!(outcome.status(), &ToolStatus::Ok);
}

/// The helper sees neither the environment nor the caller's directory.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_helper_is_isolated_and_its_death_ends_the_script() {
    let fixture = fixture();
    let engine = Engine::new(|_, _| crate::support::ok(""));
    let helper = || {
        std::fs::read_dir("/proc")
            .unwrap()
            .filter_map(Result::ok)
            .find_map(|entry| {
                let cwd = std::fs::read_link(entry.path().join("cwd")).ok()?;
                (cwd == fixture.directory).then(|| entry.path())
            })
    };
    let run = fixture.tool.invoke(context(
        &engine,
        SPIN,
        ScriptOptions::default(),
        CancellationToken::new(),
    ));
    let watch = async {
        let process = loop {
            if let Some(process) = helper() {
                break process;
            }
            sleep(Duration::from_millis(5)).await;
        };
        sleep(Duration::from_millis(300)).await;
        assert_eq!(std::fs::read(process.join("environ")).unwrap(), b"");
        let pid = process.file_name().unwrap().to_str().unwrap().to_owned();
        let killed = std::process::Command::new("kill")
            .args(["-9", &pid])
            .status();
        assert!(killed.unwrap().success());
    };
    let (outcome, ()) = tokio::join!(timeout(BOUND, run), watch);
    let outcome = outcome.unwrap().unwrap();
    assert!(
        outcome.summary().contains("stopped unexpectedly"),
        "{outcome:?}"
    );
    assert_eq!(fixture.operations.active(), 0);
}
