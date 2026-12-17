//! Stall detection and the watchdog thread's lifecycle.
use crate::prelude::*;

use std::io;
use std::sync::mpsc;
use std::time::Duration;

use iced::window;

use super::Rig;
use super::work::SMALL as SMALL_SPEC;
use crate::app::Message;
use crate::perf::{Beat, Budgets, Detector, Finding, Heartbeat, PerfMsg, Stall, Watchdog, Work};

const DEADLINE: Duration = Duration::from_secs(5);

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

fn quick() -> Budgets {
    Budgets::with_stalls(ms(1), ms(2))
}

fn thread(body: Box<dyn FnOnce() + Send>) -> io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new().spawn(body)
}

#[test]
fn a_long_phase_is_found_while_running_and_reported_when_over() {
    let mut detector = Detector::new(Budgets::default());
    let beat = Some(Beat {
        work: Work::Layout,
        since: ms(1_000),
    });
    let stall = |lasted| Stall {
        work: Work::Layout,
        lasted: ms(lasted),
    };
    assert_eq!(detector.observe(beat, ms(1_100)), None);
    assert_eq!(
        detector.observe(beat, ms(1_300)),
        Some(Finding::Ongoing(stall(300)))
    );
    assert_eq!(detector.observe(beat, ms(3_000)), None, "warned once");
    assert_eq!(
        detector.observe(None, ms(3_400)),
        Some(Finding::Over(stall(2_400)))
    );
    assert_eq!(detector.observe(None, ms(9_000)), None, "idle is no stall");
}

#[test]
fn a_stall_under_the_report_budget_is_only_logged() {
    let mut detector = Detector::new(Budgets::default());
    let beat = Some(Beat {
        work: Work::Draw,
        since: Duration::ZERO,
    });
    assert!(matches!(
        detector.observe(beat, ms(400)),
        Some(Finding::Ongoing(_))
    ));
    assert_eq!(detector.observe(None, ms(500)), None);
}

#[test]
fn the_heartbeat_restores_the_enclosing_work() {
    let beat = Heartbeat::default();
    assert_eq!(beat.read(), None);
    let outer = beat.enter(Work::Update);
    let started = beat.read().expect("running");
    assert_eq!(started.work, Work::Update);
    drop(beat.enter(Work::View));
    assert_eq!(beat.read(), Some(started));
    drop(outer);
    assert_eq!(beat.read(), None);
}

#[test]
fn the_thread_reports_a_stall_and_joins() {
    let beat = Heartbeat::default();
    let (send, stalls) = mpsc::channel();
    let dog = Watchdog::start(thread, beat.clone(), quick(), move |stall| {
        send.send(stall).unwrap_or_default();
    })
    .expect("watchdog");
    // Held until the thread has had time to poll it.
    let busy = beat.enter(Work::Event);
    std::thread::sleep(ms(350));
    drop(busy);
    let stall = stalls.recv_timeout(DEADLINE).expect("a stall");
    assert_eq!(stall.work, Work::Event);
    dog.shutdown(DEADLINE).expect("joined");
}

#[test]
fn shutdown_gives_up_on_a_stuck_thread() {
    let beat = Heartbeat::default();
    let (entered, in_report) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let dog = Watchdog::start(thread, beat.clone(), quick(), move |_| {
        entered.send(()).unwrap_or_default();
        released.recv_timeout(DEADLINE).unwrap_or_default();
    })
    .expect("watchdog");
    let busy = beat.enter(Work::Update);
    std::thread::sleep(ms(350));
    drop(busy);
    in_report.recv_timeout(DEADLINE).expect("in the report");
    let error = dog.shutdown(ms(10)).expect_err("still stuck");
    assert_eq!(error.kind(), ErrorKind::Runtime);
    drop(release);
}

#[test]
fn a_thread_that_cannot_start_leaves_the_app_unguarded() {
    let mut rig = Rig::new(SMALL_SPEC);
    let task = rig
        .app
        .perf
        .watch_with(|_| Err(io::Error::other("no threads")));
    assert_eq!(task.units(), 0);
    assert!(!rig.app.perf.watching());
}

#[test]
fn closing_stops_the_watchdog() {
    let mut rig = Rig::new(SMALL_SPEC);
    drop(rig.app.perf.watch());
    assert!(rig.app.perf.watching());
    rig.update(Message::CloseRequested(window::Id::unique()));
    assert!(!rig.app.perf.watching());
}

#[test]
fn a_reported_stall_shows_one_plain_notice() {
    let mut rig = Rig::new(SMALL_SPEC);
    rig.app.notices.clear();
    for lasted in [1_500, 2_400] {
        rig.update(Message::Perf(PerfMsg::Stalled(Stall {
            work: Work::Layout,
            lasted: ms(lasted),
        })));
    }
    let text = rig.app.notices.latest_text().expect("a notice");
    assert!(
        text.contains("stopped responding for 2.4 s") && text.contains("laying out the window"),
        "{text}"
    );
    assert_eq!(rig.app.notices.len(), 1);
}
