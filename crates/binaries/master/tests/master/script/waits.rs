//! Scripts of several sessions that wait for an answer at the same time.
use super::world::{Defaults, World};

#[tokio::test(flavor = "multi_thread")]
async fn scripts_that_wait_for_approval_do_not_block_those_of_other_sessions() {
    let mut world = World::new(Defaults::Ask).await;
    let mut waiting = Vec::new();
    // More scripts than may work at the same time.
    for n in 0..3 {
        let session = world.session("agent").await;
        let code = format!("await tools.write(path='made{n}', content='x')\nprint('wrote')");
        world.start(&session, &code).await;
        let row = world.approval(&session).await;
        waiting.push((session, row["approval"].as_str().unwrap().to_owned()));
    }
    assert_eq!(world.helpers(), 3, "each keeps its helper process");
    let other = world.session("agent").await;
    let code = "print((await tools.read_file(path='README'))['text'], 6 * 7)";
    let told = world.script(&other, code).await;
    assert!(told.contains("hello") && told.contains("42"), "{told}");

    for (n, (session, id)) in waiting.iter().enumerate() {
        let approved = world.dirs.cli(&["approve", session, id], "").await;
        assert_eq!(approved.code, 0, "{approved:?}");
        let turn = world.finished(session, 1).await;
        assert_eq!(turn.finished()["outcome"], "completed", "{turn:?}");
        assert!(world.exists(&format!("made{n}")));
        assert!(world.model.last_result().contains("wrote"));
    }
    world.stop().await;
}
