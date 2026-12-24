//! File requests of a helper that is hostile, slow or dead.
use crate::prelude::*;

use std::{sync::Mutex, time::Duration};

use agent::{
    CancelReason, FileAccess, FileCounts, FileError, FileErrorKind, FilePlace, FileReply,
    FileRequest, ScriptFiles, ScriptFolders,
    re_exports::{BoxFuture, CancellationToken, ScratchPath, WorkspacePath},
};
use frame_protocol::{
    FileData, FileFailureKind, FileForm, FilePath, FileRequest as Asked, FileValue, Message, Phase,
};
use tokio::time::timeout;

use super::{
    BOUND, CHANGE, LIMITS, SOURCE, against, blocked, call,
    peer::{Peer, SCRIPT},
    ports::{Ports, context},
    terminal,
};
use crate::{
    catalog::ScriptCatalog,
    run::{Finished, Run, Stop},
    wire::Wire,
};

/// Every file holds `text`; a scratch folder lies at `/scratch`.
pub(in crate::run::tests) struct Files {
    folders: ScriptFolders,
    delay: Duration,
    reply: Option<FileReply>,
    asked: Mutex<usize>,
}

fn files(delay: Duration, reply: Option<FileReply>) -> Ports {
    Ports {
        files: Some(Files {
            folders: ScriptFolders {
                project: "/work".to_owned(),
                scratch: "/scratch".to_owned(),
                access: FileAccess::ReadWrite,
            },
            delay,
            reply,
            asked: Mutex::new(0),
        }),
        ..Ports::default()
    }
}

impl ScriptFiles for Files {
    fn folders(&self) -> &ScriptFolders {
        &self.folders
    }

    fn locate(&self, path: &str) -> Result<FilePlace, FileError> {
        let refused = |_| FileError::new(FileErrorKind::Permission, "outside");
        match path.strip_prefix("/scratch/") {
            Some(path) => ScratchPath::new(path)
                .map(FilePlace::Scratch)
                .map_err(refused),
            None => WorkspacePath::new(path.trim_start_matches("/work/"))
                .map(FilePlace::Project)
                .map_err(refused),
        }
    }

    fn call<'a>(
        &'a self,
        _request: FileRequest,
        cancellation: CancellationToken,
    ) -> BoxFuture<'a, Result<FileReply, FileError>> {
        Box::pin(async move {
            *self.asked.lock().unwrap() += 1;
            tokio::select! {
                () = tokio::time::sleep(self.delay) => {}
                () = cancellation.cancelled() => {}
            }
            self.reply
                .clone()
                .ok_or_else(|| FileError::new(FileErrorKind::NotFound, "nothing there"))
        })
    }

    fn counts(&self) -> FileCounts {
        FileCounts::default()
    }
}

fn asked(ports: &Ports) -> usize {
    *ports.files.as_ref().unwrap().asked.lock().unwrap()
}

fn read(request_id: u64) -> Message {
    Message::File {
        request_id,
        range: CHANGE,
        request: Asked::Read {
            path: FilePath::try_new("/work/a").unwrap(),
            form: FileForm::Text,
        },
    }
}

fn write(request_id: u64) -> Message {
    Message::File {
        request_id,
        range: CHANGE,
        request: Asked::Write {
            path: FilePath::try_new("/work/a").unwrap(),
            data: FileData::Text("é".to_owned()),
        },
    }
}

#[tokio::test]
async fn hostile_file_requests_end_the_script_unserved() {
    let beyond = Message::File {
        request_id: 1,
        range: SourceRange { start: 0, end: 999 },
        request: Asked::List {
            path: FilePath::try_new("/work").unwrap(),
        },
    };
    let cases = [
        vec![(Phase::Compute, beyond)],
        // Numbers that belong to the writes behind file requests.
        vec![(Phase::Compute, read(1 << 63))],
        vec![(
            Phase::Compute,
            call(1 << 63, "change", CallSite::Awaited, CHANGE),
        )],
        vec![(Phase::Suspension, read(1))],
    ];
    for frames in cases {
        let ports = files(Duration::ZERO, None);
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
        assert!(matches!(finished.stop, Stop::Failed(_)), "{shown}");
        assert_eq!(asked(&ports), 0, "{shown}");
        assert!(ports.admitted.lock().unwrap().is_empty(), "{shown}");
    }
}

/// Without folders, or with a request open, asking is a fault and not an answer.
#[tokio::test]
async fn a_request_out_of_turn_breaks_the_conversation() {
    let slow = files(Duration::from_secs(60), None);
    for (ports, count) in [(Ports::default(), 1), (slow, 2)] {
        let finished = against(&ports, LIMITS, async |mut peer: Peer| {
            peer.reach_compute().await;
            for id in 1..=count {
                let phase = if id == 1 {
                    Phase::Compute
                } else {
                    Phase::Suspension
                };
                peer.send(phase, read(id)).await;
            }
            peer
        })
        .await
        .unwrap();
        assert!(matches!(finished.stop, Stop::Failed(_)), "{finished:?}");
    }
}

/// Waiting for a file is not computing, and the results of calls wait until the script blocks.
#[tokio::test]
async fn a_slow_file_is_waited_for_beside_calls() {
    let ports = files(
        Duration::from_millis(600),
        Some(FileReply::Text("text".to_owned())),
    );
    let finished = against(&ports, LIMITS, async |mut peer: Peer| {
        peer.reach_compute().await;
        peer.send(Phase::Compute, call(0, "look", CallSite::Unproven, CHANGE))
            .await;
        peer.send(Phase::Compute, read(1)).await;
        let answer = Message::FileResult {
            request_id: 1,
            result: Ok(FileValue::Content(FileData::Text("text".to_owned()))),
        };
        assert_eq!(peer.receive().await, Some(answer));
        assert_eq!(peer.receive().await, Some(Message::Resume));
        peer.send(Phase::Compute, blocked(&[0], super::GATHER))
            .await;
        assert!(matches!(
            peer.receive().await,
            Some(Message::Results { .. })
        ));
        peer.receive().await;
        peer.send(Phase::Compute, terminal()).await;
        peer
    })
    .await
    .unwrap();
    assert_eq!(finished.stop, Stop::Complete);
    assert_eq!(finished.undelivered, 0);
}

#[tokio::test]
async fn a_write_is_a_child_and_answers_with_its_length() {
    let ports = files(Duration::ZERO, None);
    let finished = against(&ports, LIMITS, async |mut peer: Peer| {
        peer.reach_compute().await;
        peer.send(Phase::Compute, write(5)).await;
        let answer = Message::FileResult {
            request_id: 5,
            result: Ok(FileValue::Written(1)),
        };
        assert_eq!(peer.receive().await, Some(answer));
        assert_eq!(peer.receive().await, Some(Message::Resume));
        peer.send(Phase::Compute, terminal()).await;
        peer
    })
    .await
    .unwrap();
    assert_eq!(finished.stop, Stop::Complete);
    assert_eq!(*ports.admitted.lock().unwrap(), ["write"]);
    assert_eq!((finished.undelivered, finished.unwritten), (0, None));
    assert_eq!(asked(&ports), 0);
}

/// Drives a script to its end while its helper dies, or while the turn is cancelled.
async fn cut(ports: &Ports, message: Message, cancel: bool) -> Finished {
    let context = context(ports, SOURCE);
    let token = context.cancellation().clone();
    let catalog = ScriptCatalog::new(context.callables());
    let (master, pipe) = tokio::io::duplex(1 << 16);
    let (from, to) = tokio::io::split(master);
    let mut run = Run::new(Wire::new(from, to, SCRIPT), &context, &catalog, LIMITS);
    let helper = async {
        let mut peer = Peer::new(pipe);
        peer.reach_compute().await;
        peer.send(Phase::Compute, message).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        if cancel {
            token.cancel();
            return Some(peer);
        }
        None
    };
    let (stop, _pipe) = tokio::join!(timeout(BOUND, run.drive()), helper);
    let stop = stop.unwrap().unwrap();
    assert_eq!(stop, if cancel { Stop::Cancelled } else { Stop::Lost });
    timeout(BOUND, run.close(stop)).await.unwrap()
}

#[tokio::test]
async fn a_lost_helper_or_a_stop_ends_a_waiting_request() {
    for cancel in [false, true] {
        let ports = files(Duration::from_secs(60), None);
        let finished = cut(&ports, read(1), cancel).await;
        assert_eq!(finished.unwritten, None);

        let ports = Ports {
            delay: Duration::from_secs(60),
            ..files(Duration::ZERO, None)
        };
        let finished = cut(&ports, write(1), cancel).await;
        assert_eq!(
            finished.unwritten.as_deref(),
            Some("'a' may not have been written: the script ended first.")
        );
        assert!(finished.unstarted.is_empty());
        assert!(ports.cancelled.lock().unwrap().is_some());
        assert_ne!(
            *ports.cancelled.lock().unwrap(),
            Some(CancelReason::ScriptEnded)
        );
    }
}

/// What the port gives is checked before the helper gets it.
#[tokio::test]
async fn an_answer_that_no_frame_can_carry_is_a_failure() {
    let long = FileReply::Names(vec!["n".repeat(255); 140_000]);
    let path = FileReply::Path("p".repeat(5000));
    for (reply, wanted) in [(long, "too long to list"), (path, "is too long")] {
        let ports = files(Duration::ZERO, Some(reply));
        let finished = against(&ports, LIMITS, async |mut peer: Peer| {
            peer.reach_compute().await;
            peer.send(Phase::Compute, read(1)).await;
            let Some(Message::FileResult {
                result: Err(failure),
                ..
            }) = peer.receive().await
            else {
                panic!("a failure");
            };
            assert_eq!(failure.kind, FileFailureKind::TooLarge);
            assert!(failure.text.contains(wanted), "{failure:?}");
            peer.receive().await;
            peer.send(Phase::Compute, terminal()).await;
            peer
        })
        .await
        .unwrap();
        assert_eq!(finished.stop, Stop::Complete);
    }
}
