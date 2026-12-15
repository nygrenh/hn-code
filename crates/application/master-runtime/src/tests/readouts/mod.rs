//! Read-only session reads share one bounded handle per session instead of opening a
//! database pair per call.
use crate::prelude::*;

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};

use base::BoxFuture;
use session::{OpenMode, SessionCommit, SessionDb, SessionMeta, SessionStore};
use session_sqlite::SqliteSessionStore;
use tokio::time::timeout;

use super::fixtures::{Env, WAIT, create, device, key, register, shutdown};

/// Counts read-only opens and can make them fail.
#[derive(Default)]
struct Counting {
    inner: SqliteSessionStore,
    read_opens: AtomicUsize,
    unreadable: AtomicBool,
}

impl SessionStore for Counting {
    fn create<'a>(
        &'a self,
        path: &'a Path,
        meta: SessionMeta,
        genesis: SessionCommit,
    ) -> BoxFuture<'a, Result<Box<dyn SessionDb>, session::Error>> {
        self.inner.create(path, meta, genesis)
    }

    fn open<'a>(
        &'a self,
        path: &'a Path,
        mode: OpenMode,
    ) -> BoxFuture<'a, Result<Box<dyn SessionDb>, session::Error>> {
        if mode == OpenMode::ReadOnly {
            self.read_opens.fetch_add(1, Ordering::SeqCst);
            if self.unreadable.load(Ordering::SeqCst) {
                let absent = path.with_file_name("absent.db");
                return Box::pin(async move { self.inner.open(&absent, mode).await });
            }
        }
        self.inner.open(path, mode)
    }
}

fn counted() -> (Env, Arc<Counting>) {
    let store = Arc::new(Counting::default());
    let mut env = Env::new(Vec::new());
    env.session_store = Some(Arc::clone(&store) as Arc<dyn SessionStore>);
    (env, store)
}

#[tokio::test(flavor = "multi_thread")]
async fn repeated_reads_of_one_session_open_one_read_handle() {
    let (env, store) = counted();
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let session_id = create(&runtime, &project, None).await.parts().session_id;
    let first = runtime.session_readout(session_id).await.expect("readout");

    let started = Instant::now();
    for _ in 0..200 {
        let readout = runtime.session_readout(session_id).await.expect("readout");
        assert_eq!(readout, first);
        runtime
            .list_approvals(Some(session_id), crate::ApprovalListing::Pending, 10)
            .await
            .expect("approvals");
    }
    eprintln!("400 reads took {:?}", started.elapsed());
    assert_eq!(store.read_opens.load(Ordering::SeqCst), 1);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_session_reads_as_gone_and_its_handle_is_released() {
    let (env, store) = counted();
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let session_id = create(&runtime, &project, None).await.parts().session_id;
    runtime.session_readout(session_id).await.expect("readout");
    timeout(WAIT, runtime.delete_session(session_id, device(), key()))
        .await
        .expect("delete in time")
        .expect("delete");

    let error = runtime
        .session_readout(session_id)
        .await
        .expect_err("gone session");
    assert!(
        matches!(
            error.kind(),
            ErrorKind::Catalog {
                kind: catalog::ErrorKind::NotFound { .. }
            }
        ),
        "{error:?}"
    );
    assert_eq!(store.read_opens.load(Ordering::SeqCst), 1);
    assert!(runtime.shared().readers.is_empty().await);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_database_is_a_store_error_and_is_not_cached() {
    let (env, store) = counted();
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let session_id = create(&runtime, &project, None).await.parts().session_id;
    store.unreadable.store(true, Ordering::SeqCst);

    let error = runtime
        .session_readout(session_id)
        .await
        .expect_err("unreadable");
    assert!(
        matches!(error.kind(), ErrorKind::SessionStore { .. }),
        "{error:?}"
    );
    assert!(runtime.shared().readers.is_empty().await);

    store.unreadable.store(false, Ordering::SeqCst);
    runtime
        .session_readout(session_id)
        .await
        .expect("recovered");
    assert_eq!(store.read_opens.load(Ordering::SeqCst), 2);
    shutdown(runtime).await;
}
