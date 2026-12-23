//! Stop, shutdown and crash while a script is at work.
use std::time::Duration;

use super::world::{Defaults, World};

const SPIN: &str = "await tools.write(path='spinning', content='')\nwhile True:\n    pass";
const COMMAND: &str = "await tools.run_command(command='touch running; sleep 4; touch late')";

/// Stops the running turn, waits for its end and shows that the session works on.
async fn stop_and_go_on(world: &World, session: &str) {
    let stopped = world.dirs.cli(&["stop", "--session", session], "").await;
    assert_eq!(stopped.code, 0, "{stopped:?}");
    let turn = world.finished(session, 1).await;
    assert_eq!(turn.finished()["outcome"], "stopped", "{turn:?}");
    world
        .poll("the end of the helper", async || {
            (world.helpers() == 0).then_some(())
        })
        .await;
    let told = world.script(session, "print('alive', 6 * 7)").await;
    assert!(told.contains("alive 42"), "{told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_ends_a_computing_script() {
    let mut world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    world.start(&session, SPIN).await;
    world.poll_file("spinning").await;
    assert_eq!(world.helpers(), 1);
    stop_and_go_on(&world, &session).await;
    world.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_ends_the_command_a_script_waits_for() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    world.start(&session, COMMAND).await;
    world.poll_file("running").await;
    stop_and_go_on(&world, &session).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(!world.exists("late"), "the command died with the stop");
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_ends_a_script_that_waits_for_an_approval() {
    let world = World::new(Defaults::Ask).await;
    let session = world.session("agent").await;
    world
        .start(&session, "await tools.write(path='made', content='')")
        .await;
    let approval = world.approval(&session).await;
    stop_and_go_on(&world, &session).await;
    let id = approval["approval"].as_str().unwrap();
    let late = world.dirs.cli(&["approve", &session, id], "").await;
    assert_eq!(late.code, 11, "the approval ended with the turn: {late:?}");
    assert!(!world.exists("made"));
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_ends_a_running_script_and_its_command() {
    let mut world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    world.start(&session, COMMAND).await;
    world.poll_file("running").await;
    world.stop().await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(!world.exists("late"), "the command died with the master");
    world.restart().await;
    let turn = world.finished(&session, 1).await;
    assert_eq!(turn.finished()["outcome"], "interrupted", "{turn:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_master_that_lost_its_directory_ends_the_running_command() {
    let mut world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    world.start(&session, COMMAND).await;
    world.poll_file("running").await;
    let status = world.lose_directory().await;
    assert_eq!(status.code(), Some(5), "{}", world.dirs.logs());
    assert!(!world.dirs.data().exists(), "nothing is made at the path");
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(!world.exists("late"), "the command died with the master");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_interrupts_the_script_and_the_session_opens_again() {
    let mut world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    world.start(&session, SPIN).await;
    world.poll_file("spinning").await;
    world.crash().await;
    world
        .poll("the end of the orphaned helper", async || {
            (world.helpers() == 0).then_some(())
        })
        .await;
    world.restart().await;
    let turn = world.finished(&session, 1).await;
    assert_eq!(turn.finished()["outcome"], "interrupted", "{turn:?}");
    assert_eq!(turn.of("turn_started").len(), 1, "nothing is run again");
    let told = world
        .script(
            &session,
            "print((await tools.read_file(path='README'))['text'])",
        )
        .await;
    assert!(told.contains("hello"), "{told}");
}
