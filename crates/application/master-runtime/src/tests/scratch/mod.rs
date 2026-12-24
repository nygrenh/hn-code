//! Clients' reads of a scratch folder: refusals, changes, deletion and bounds.
use crate::prelude::*;

use std::{fs, path::PathBuf, sync::Arc, time::Duration};

use id_base::SessionId;
use tokio::time::timeout;

use super::fixtures::{Env, WAIT, config, create, device, key, register, shutdown, wait_for};
use crate::{MasterRuntime, ScratchPart, ScratchProblem, ScratchRange};

async fn started(env: &Env, runtime: &MasterRuntime) -> (SessionId, PathBuf) {
    let project = register(runtime, env).await;
    let session_id = create(runtime, &project, None).await.parts().session_id;
    (session_id, env.session_dir(session_id).join("scratch"))
}

fn range(path: &str, offset: u64, stamp: Option<integrity_base::BlobDigest>) -> ScratchRange {
    ScratchRange {
        path: path.to_owned(),
        offset,
        len: 4,
        stamp,
    }
}

fn problem<T: std::fmt::Debug>(result: Result<T, Error>) -> ScratchProblem {
    match result.expect_err("a refusal").kind() {
        ErrorKind::Scratch { problem } => problem,
        other => panic!("a scratch problem, got {other:?}"),
    }
}

fn is_gone(error: &Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::Catalog {
            kind: catalog::ErrorKind::NotFound {
                entity: catalog::CatalogEntity::Session
            }
        }
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_without_scratch_lists_as_empty_and_an_archived_one_is_read() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let (session_id, scratch) = started(&env, &runtime).await;
    let listed = runtime
        .list_scratch(session_id, String::new(), None, 10)
        .await
        .expect("list");
    assert!(listed.entries().is_empty() && !listed.has_more());
    assert!(!scratch.exists(), "reading creates nothing");
    fs::create_dir(&scratch).expect("scratch");
    fs::write(scratch.join("plan.md"), "123456").expect("file");
    runtime
        .archive_session(session_id, device(), key())
        .await
        .expect("archive");
    let listed = runtime
        .list_scratch(session_id, String::new(), None, 10)
        .await
        .expect("list");
    assert_eq!(listed.entries().len(), 1);
    let ScratchPart {
        total_size,
        stamp,
        data,
        ..
    } = runtime
        .read_scratch(session_id, range("plan.md", 0, None))
        .await
        .expect("read");
    assert_eq!((total_size, data.as_slice()), (6, &b"1234"[..]));
    let rest = runtime
        .read_scratch(session_id, range("plan.md", 4, Some(stamp)))
        .await
        .expect("rest");
    assert_eq!(rest.data, b"56");
    shutdown(runtime).await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn every_path_that_cannot_be_read_tells_its_problem() {
    use std::os::unix::{ffi::OsStringExt, fs::PermissionsExt, fs::symlink};

    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let (session_id, scratch) = started(&env, &runtime).await;
    fs::create_dir_all(scratch.join("folder")).expect("folder");
    let odd = std::ffi::OsString::from_vec(vec![b'o', 0xFF]);
    fs::write(scratch.join(odd), "").expect("file");
    for (link, target) in [
        ("up", "../session.db"),
        ("repo", env.repo.to_str().expect("utf-8")),
    ] {
        symlink(target, scratch.join(link)).expect("link");
    }
    let closed = scratch.join("closed");
    fs::write(&closed, "x").expect("file");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).expect("mode");
    let absolute = scratch.join("folder").display().to_string();
    let long = "n".repeat(300);
    let cases = [
        ("none", ScratchProblem::Missing),
        ("folder/none/deeper", ScratchProblem::Missing),
        (long.as_str(), ScratchProblem::Missing),
        ("folder", ScratchProblem::IsFolder),
        ("", ScratchProblem::IsFolder),
        ("../session.db", ScratchProblem::Outside),
        ("folder/../../session.db", ScratchProblem::Outside),
        (absolute.as_str(), ScratchProblem::Outside),
        ("/etc/passwd", ScratchProblem::Outside),
        ("up", ScratchProblem::Outside),
        ("repo/.git/HEAD", ScratchProblem::Outside),
        ("o\u{FFFD}", ScratchProblem::NotUtf8),
        ("closed", ScratchProblem::Denied),
    ];
    for (path, wanted) in cases {
        let read = runtime.read_scratch(session_id, range(path, 0, None)).await;
        assert_eq!(problem(read), wanted, "{path}");
    }
    let listed = runtime
        .list_scratch(session_id, "closed".into(), None, 10)
        .await;
    assert_eq!(problem(listed), ScratchProblem::NotFolder);
    let nul = runtime
        .read_scratch(session_id, range("a\0b", 0, None))
        .await;
    assert_eq!(
        nul.expect_err("a refusal").kind(),
        ErrorKind::Invalid { field: "path" }
    );
    let unknown = SessionId::random().expect("id");
    let read = runtime.read_scratch(unknown, range("f", 0, None)).await;
    assert!(is_gone(&read.expect_err("no session")));
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_file_is_refused_even_when_it_got_shorter() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let (session_id, scratch) = started(&env, &runtime).await;
    fs::create_dir(&scratch).expect("scratch");
    let file = scratch.join("f");
    let read = |offset, stamp| runtime.read_scratch(session_id, range("f", offset, stamp));
    for change in ["AAAABBBB", "aa", ""] {
        fs::write(&file, "aaaabbbb").expect("file");
        let first = read(0, None).await.expect("first");
        fs::write(&file, change).expect("change");
        let next = read(4, Some(first.stamp)).await;
        assert_eq!(problem(next), ScratchProblem::Changed, "{change:?}");
    }
    fs::write(&file, "aa").expect("file");
    let stamp = read(0, None).await.expect("first").stamp;
    let past = read(3, Some(stamp)).await.expect_err("past the end");
    assert_eq!(past.kind(), ErrorKind::Invalid { field: "offset" });
    fs::remove_file(&file).expect("remove");
    fs::create_dir(&file).expect("folder");
    let replaced = read(0, Some(stamp)).await;
    assert_eq!(problem(replaced), ScratchProblem::IsFolder);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_deleted_during_a_read_is_gone_and_not_empty() {
    let env = Env::new(Vec::new());
    let runtime = Arc::new(env.start().await);
    let (session_id, scratch) = started(&env, &runtime).await;
    fs::create_dir(&scratch).expect("scratch");
    fs::write(scratch.join("f"), "text").expect("file");
    let slots = runtime.scratch_slots();
    let all = u32::try_from(slots.available_permits()).expect("slots");
    let held = slots.acquire_many(all).await.expect("slots");
    let reads: Vec<_> = (0..2)
        .map(|list| {
            let runtime = Arc::clone(&runtime);
            tokio::spawn(async move {
                if list == 0 {
                    let listed = runtime.list_scratch(session_id, String::new(), None, 10);
                    listed.await.map(drop)
                } else {
                    let read = runtime.read_scratch(session_id, range("f", 0, None));
                    read.await.map(drop)
                }
            })
        })
        .collect();
    // Both have passed the first check of the session once they wait for a slot.
    tokio::time::sleep(Duration::from_millis(200)).await;
    runtime
        .delete_session(session_id, device(), key())
        .await
        .expect("delete");
    drop(held);
    for read in reads {
        let ended = timeout(WAIT, read).await.expect("in time").expect("join");
        assert!(is_gone(&ended.expect_err("gone")));
    }
    assert!(!scratch.exists());
    shutdown(Arc::into_inner(runtime).expect("the only owner")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_read_times_out_and_dropped_reads_give_their_slots_back() {
    let env = Env::new(Vec::new());
    let runtime = env
        .try_start(config(|parts| {
            parts.store_op_deadline = Duration::from_millis(800);
        }))
        .await
        .expect("start");
    let (session_id, scratch) = started(&env, &runtime).await;
    fs::create_dir(&scratch).expect("scratch");
    fs::write(scratch.join("f"), "text").expect("file");
    let slots = runtime.scratch_slots();
    let all = slots.available_permits();
    let held = slots
        .acquire_many(u32::try_from(all).expect("slots"))
        .await
        .expect("slots");
    let read = runtime.read_scratch(session_id, range("f", 0, None)).await;
    assert_eq!(read.expect_err("no slot").kind(), ErrorKind::Timeout);
    drop(held);
    for wait in 0..40 {
        let read = runtime.read_scratch(session_id, range("f", 0, None));
        // The caller stops waiting at any moment of the read.
        let _dropped = timeout(Duration::from_micros(wait * 50), read).await;
    }
    wait_for("every slot", || async {
        (slots.available_permits() == all).then_some(())
    })
    .await;
    let read = runtime.read_scratch(session_id, range("f", 0, None)).await;
    assert_eq!(read.expect("read").data, b"text");
    shutdown(runtime).await;
}
