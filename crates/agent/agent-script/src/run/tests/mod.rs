#![allow(
    clippy::assertions_on_result_states,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_used,
    clippy::panic,
    clippy::unreachable,
    reason = "test assertions and fixtures"
)]
use crate::prelude::*;

use std::time::Duration;

use agent::CancelReason;
use frame_protocol::{Message, Phase, TerminalStatus};
use tokio::time::timeout;

use super::{Finished, Limits, Run, Stop};
use crate::{catalog::ScriptCatalog, wire::Wire};
use peer::{Peer, SCRIPT};
use ports::{Ports, Said, context};

mod files;
mod peer;
mod ports;

const BOUND: Duration = Duration::from_secs(20);
const SOURCE: &str = "import asyncio\nawait asyncio.gather(tools.change(), tools.look())\n";
const CHANGE: SourceRange = SourceRange { start: 36, end: 50 };
const GATHER: SourceRange = SourceRange { start: 15, end: 65 };

const LIMITS: Limits = Limits {
    startup: Duration::from_secs(5),
    check: Duration::from_secs(5),
    compute: Duration::from_millis(200),
    grace: Duration::from_millis(100),
    drain: Duration::from_secs(5),
    output_bytes: 1000,
};

/// Runs the driver against `helper`; a dropped peer is a dead helper.
async fn against<F: Future<Output = Peer>>(
    ports: &Ports,
    limits: Limits,
    helper: impl FnOnce(Peer) -> F,
) -> Result<Finished, Error> {
    let context = context(ports, SOURCE);
    let catalog = ScriptCatalog::new(context.callables());
    let (master, pipe) = tokio::io::duplex(1 << 16);
    let (read, write) = tokio::io::split(master);
    let mut run = Run::new(Wire::new(read, write, SCRIPT), &context, &catalog, limits);
    let driven = async {
        let stop = run.drive().await?;
        Ok(run.close(stop).await)
    };
    let helper = async {
        let _pipe = helper(Peer::new(pipe)).await;
        std::future::pending::<()>().await;
    };
    timeout(BOUND, async {
        tokio::select! {
            finished = driven => finished,
            () = helper => unreachable!("the helper side never ends"),
        }
    })
    .await
    .unwrap()
}

fn call(call_id: u64, name: &str, site: CallSite, range: SourceRange) -> Message {
    Message::Call {
        call_id,
        name: name.to_owned(),
        args: b"{}".to_vec(),
        site,
        range,
    }
}

fn blocked(call_ids: &[u64], await_range: SourceRange) -> Message {
    Message::Blocked {
        call_ids: call_ids.to_vec(),
        await_range,
    }
}

const GATHERED: CallSite = CallSite::Gathered {
    await_range: GATHER,
    repeats: false,
};

#[tokio::test]
async fn ranges_match_the_source() {
    assert_eq!(&SOURCE[36..50], "tools.change()");
    assert_eq!(&SOURCE[15..65], SOURCE.lines().nth(1).unwrap());
}

/// Whatever the helper claims, nothing it may not say reaches the engine.
#[tokio::test]
async fn hostile_frames_end_the_script_without_a_child() {
    let beyond = SourceRange { start: 0, end: 999 };
    let cases: Vec<Vec<(Phase, Message)>> = vec![
        vec![(Phase::Compute, call(0, "remove", CallSite::Awaited, CHANGE))],
        vec![(Phase::Compute, call(0, "change", CallSite::Awaited, beyond))],
        vec![(Phase::Compute, blocked(&[0], GATHER))],
        vec![(
            Phase::Suspension,
            call(0, "change", CallSite::Awaited, CHANGE),
        )],
        vec![
            (Phase::Compute, call(0, "change", GATHERED, CHANGE)),
            (Phase::Compute, blocked(&[0, 1], GATHER)),
        ],
        // The call must lie inside the gather it claims.
        vec![(
            Phase::Compute,
            call(
                0,
                "change",
                CallSite::Gathered {
                    await_range: SourceRange { start: 0, end: 5 },
                    repeats: false,
                },
                CHANGE,
            ),
        )],
        vec![(Phase::Compute, Message::StartupAck)],
        vec![(Phase::Compute, Message::TransferAck { transfer_id: 7 })],
    ];
    for frames in cases {
        let ports = Ports::default();
        let shown = format!("{frames:?}");
        let finished = against(&ports, LIMITS, async |mut peer: Peer| {
            peer.reach_compute().await;
            for (phase, message) in frames {
                peer.send(phase, message).await;
            }
            peer
        })
        .await
        .unwrap();
        assert!(
            matches!(finished.stop, Stop::Failed(_)),
            "{shown}: {finished:?}"
        );
        assert!(ports.admitted.lock().unwrap().is_empty(), "{shown}");
        assert_eq!(
            *ports.cancelled.lock().unwrap(),
            Some(CancelReason::ScriptFailed)
        );
    }
}

#[tokio::test]
async fn an_effect_starts_only_at_its_own_gather() {
    for (range, starts) in [(GATHER, true), (CHANGE, false)] {
        let ports = Ports::default();
        let finished = against(&ports, LIMITS, async |mut peer: Peer| {
            peer.reach_compute().await;
            peer.send(Phase::Compute, call(4, "change", GATHERED, CHANGE))
                .await;
            peer.send(Phase::Compute, blocked(&[4], range)).await;
            if starts {
                assert!(matches!(peer.receive().await, Some(Message::Results { items }) if items[0].call_id == 4));
                assert_eq!(peer.receive().await, Some(Message::Resume));
                peer.send(Phase::Compute, terminal()).await;
            }
            peer
        })
        .await
        .unwrap();
        let expected = if starts {
            Stop::Complete
        } else {
            Stop::Stalled
        };
        assert_eq!(finished.stop, expected);
        assert_eq!(ports.admitted.lock().unwrap().len(), usize::from(starts));
        assert_eq!(finished.unstarted.len(), usize::from(!starts));
    }
}

/// A script that says it succeeded after a denial-like cut cannot take it back,
/// and one that ends with an effect held never starts it.
#[tokio::test]
async fn success_leaves_held_effects_unstarted() {
    let ports = Ports::default();
    let finished = against(&ports, LIMITS, async |mut peer: Peer| {
        peer.reach_compute().await;
        peer.send(
            Phase::Compute,
            call(0, "change", CallSite::Unproven, CHANGE),
        )
        .await;
        peer.send(Phase::Compute, terminal()).await;
        peer
    })
    .await
    .unwrap();
    assert_eq!(finished.stop, Stop::Complete);
    assert_eq!(finished.unstarted, ["change"]);
    assert!(ports.admitted.lock().unwrap().is_empty());
}

fn terminal() -> Message {
    Message::Terminal {
        status: TerminalStatus::Ok,
        diagnostic: None,
    }
}

#[tokio::test]
async fn waiting_for_a_child_is_free_and_computing_is_not() {
    let ports = Ports {
        delay: Duration::from_millis(900),
        ..Ports::default()
    };
    let finished = against(&ports, LIMITS, async |mut peer: Peer| {
        peer.reach_compute().await;
        peer.send(Phase::Compute, call(0, "look", CallSite::Unproven, CHANGE))
            .await;
        peer.send(Phase::Compute, blocked(&[0], GATHER)).await;
        assert!(matches!(
            peer.receive().await,
            Some(Message::Results { .. })
        ));
        peer.receive().await;
        // Computes on without a word.
        peer
    })
    .await
    .unwrap();
    assert!(matches!(finished.stop, Stop::OutOfTime(_)), "{finished:?}");
    assert_eq!(finished.undelivered, 0);
}

#[tokio::test]
async fn the_compute_allowance_is_not_renewed_by_resuming() {
    let ports = Ports::default();
    let mut resumed = 0;
    let finished = against(&ports, LIMITS, async |mut peer: Peer| {
        peer.reach_compute().await;
        for id in 0.. {
            tokio::time::sleep(Duration::from_millis(60)).await;
            peer.send(Phase::Compute, call(id, "look", CallSite::Unproven, CHANGE))
                .await;
            peer.send(Phase::Compute, blocked(&[id], GATHER)).await;
            if peer.receive().await.is_none() {
                break;
            }
            peer.receive().await;
            resumed += 1;
        }
        peer
    })
    .await
    .unwrap();
    assert!(matches!(finished.stop, Stop::OutOfTime(_)), "{finished:?}");
    assert!((1..=5).contains(&resumed), "{resumed}");
}

#[tokio::test]
async fn broken_streams_are_told_apart() {
    let ports = Ports::default();
    // A length no frame may have, refused before its body.
    let finished = against(&ports, LIMITS, async |mut peer: Peer| {
        peer.reach_compute().await;
        peer.raw(&u32::MAX.to_be_bytes()).await;
        peer
    })
    .await
    .unwrap();
    assert!(matches!(finished.stop, Stop::Failed(_)), "{finished:?}");

    let context = context(&ports, SOURCE);
    let catalog = ScriptCatalog::new(context.callables());
    let (master, pipe) = tokio::io::duplex(1 << 16);
    let (read, write) = tokio::io::split(master);
    let mut run = Run::new(Wire::new(read, write, SCRIPT), &context, &catalog, LIMITS);
    let dies = async {
        let mut peer = Peer::new(pipe);
        peer.reach_compute().await;
        peer.raw(&[0, 0]).await;
    };
    let (stop, ()) = tokio::join!(timeout(BOUND, run.drive()), dies);
    assert_eq!(stop.unwrap().unwrap(), Stop::Lost);
}

#[tokio::test]
async fn a_helper_that_does_not_match_or_answer_is_an_error() {
    let ports = Ports::default();
    let error = against(&ports, LIMITS, async |mut peer: Peer| {
        peer.receive().await;
        peer.send(
            Phase::Launch,
            Message::HelloAck {
                protocol: frame_protocol::PROTOCOL_VERSION,
                build_id: "older".to_owned(),
            },
        )
        .await;
        peer
    })
    .await
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Protocol);

    let limits = Limits {
        startup: Duration::from_millis(100),
        ..LIMITS
    };
    let error = against(&ports, limits, async |peer: Peer| peer)
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Deadline);
}

/// Plays a script that waits for one call and then ends, or is cut off.
async fn waits_for_one_call(mut peer: Peer) -> Peer {
    peer.reach_compute().await;
    peer.send(Phase::Compute, call(0, "look", CallSite::Unproven, CHANGE))
        .await;
    peer.send(Phase::Compute, blocked(&[0], GATHER)).await;
    if peer.receive().await.is_some() {
        peer.receive().await;
        peer.send(Phase::Compute, terminal()).await;
    }
    peer
}

#[tokio::test]
async fn a_blocked_script_rests_and_goes_on_only_when_it_may() {
    let ports = Ports {
        delay: Duration::from_millis(50),
        gate: Some(tokio::sync::Semaphore::new(0)),
        ..Ports::default()
    };
    // Standing in line is longer than all the computing time and the bound of an answer.
    let limits = Limits {
        startup: Duration::from_millis(300),
        ..LIMITS
    };
    let opened = async {
        tokio::time::sleep(Duration::from_millis(900)).await;
        assert_eq!(*ports.work.lock().unwrap(), [Said::Rests]);
        ports.gate.as_ref().unwrap().add_permits(1);
    };
    let (finished, ()) = tokio::join!(against(&ports, limits, waits_for_one_call), opened);
    let finished = finished.unwrap();
    assert_eq!(finished.stop, Stop::Complete);
    assert_eq!(finished.undelivered, 0);
    assert_eq!(*ports.work.lock().unwrap(), [Said::Rests, Said::GoesOn]);
}

#[tokio::test]
async fn a_script_cut_off_in_line_reports_its_result_as_undelivered() {
    let ports = Ports {
        gate: Some(tokio::sync::Semaphore::new(0)),
        ..Ports::default()
    };
    let context = context(&ports, SOURCE);
    let catalog = ScriptCatalog::new(context.callables());
    let (master, pipe) = tokio::io::duplex(1 << 16);
    let (read, write) = tokio::io::split(master);
    let mut run = Run::new(Wire::new(read, write, SCRIPT), &context, &catalog, LIMITS);
    let driven = async {
        tokio::select! {
            stop = run.drive() => stop.unwrap(),
            _peer = async {
                waits_for_one_call(Peer::new(pipe)).await;
                std::future::pending::<()>().await;
            } => unreachable!("the helper side never ends"),
        }
    };
    let cut = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        context.cancellation().cancel();
    };
    let (stop, ()) = timeout(BOUND, async { tokio::join!(driven, cut) })
        .await
        .unwrap();
    assert_eq!(stop, Stop::Cancelled);
    assert_eq!(run.close(stop).await.undelivered, 1);
}
