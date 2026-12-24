//! `ListScratch` and `ReadScratch` over the wire, in both codecs.

use std::{collections::BTreeSet, ffi::OsString, os::unix::ffi::OsStringExt, path::PathBuf};

use id_base::SessionId;
use protocol::{
    ArchiveSession, ClientBody, DeleteSession, End, ErrorCode, ErrorDetail, GetSession,
    InvalidRequestReason, ListScratch, MAX_BLOB_CHUNK_JSON, MAX_BLOB_CHUNK_POSTCARD,
    MAX_SCRATCH_ENTRIES, NotFoundEntity, PreconditionCurrent, ReadScratch, ScratchChunk,
    ScratchKind, ScratchNameW, ScratchPage, ServerBody, WireBytes, WireCodec, WireDigest,
};

use crate::{
    client::{Client, error},
    fixture::{Master, bounded},
    key, session, turn,
};

fn list(session: SessionId, path: &str, after: Option<WireBytes>) -> ClientBody {
    ClientBody::ListScratch(ListScratch {
        session_id: session,
        path: path.to_owned(),
        after,
        limit: u16::try_from(MAX_SCRATCH_ENTRIES).unwrap(),
    })
}

fn read(
    session: SessionId,
    path: &str,
    offset: u64,
    len: usize,
    stamp: Option<WireDigest>,
) -> ClientBody {
    ClientBody::ReadScratch(ReadScratch {
        session_id: session,
        path: path.to_owned(),
        offset,
        len: u32::try_from(len).unwrap(),
        stamp,
    })
}

fn page(body: ServerBody) -> ScratchPage {
    match body {
        ServerBody::ScratchPage(page) => page,
        other => panic!("not listed: {other:?}"),
    }
}

fn chunk(body: ServerBody) -> ScratchChunk {
    match body {
        ServerBody::ScratchChunk(chunk) => chunk,
        other => panic!("not read: {other:?}"),
    }
}

fn detail(body: ServerBody) -> ErrorDetail {
    error(body).detail().unwrap().unwrap()
}

fn refused_path(body: ServerBody) -> InvalidRequestReason {
    match detail(body) {
        ErrorDetail::InvalidRequest { field, reason } if field == "path" => reason,
        other => panic!("not a refused path: {other:?}"),
    }
}

fn scratch(master: &Master, session: SessionId) -> PathBuf {
    let scratch = master
        .data
        .join("sessions")
        .join(session.to_string())
        .join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    scratch
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_large_folder_is_listed_whole_in_frames_that_fit_in_both_codecs() {
    bounded(async {
        let master = Master::start().await;
        for codec in [WireCodec::Json, WireCodec::Postcard] {
            let mut client = Client::paired(&master, codec).await;
            let session = session(&master, &mut client).await;
            assert_eq!(
                page(client.request(list(session, "", None)).await),
                ScratchPage {
                    entries: Vec::new(),
                    next: None
                }
            );
            let scratch = scratch(&master, session);
            // Control characters take six bytes each in JSON.
            let names: BTreeSet<String> = (0..MAX_SCRATCH_ENTRIES + 90)
                .map(|n| format!("{n:04}{}", "\u{1}".repeat(240)))
                .collect();
            for name in &names {
                std::fs::write(scratch.join(name), "").unwrap();
            }
            std::fs::write(scratch.join(OsString::from_vec(vec![0xFE])), "").unwrap();
            let (mut seen, mut after, mut pages) = (Vec::new(), None, 0);
            loop {
                let page = page(client.request(list(session, "", after)).await);
                pages += 1;
                seen.extend(page.entries);
                after = page.next;
                if after.is_none() {
                    break;
                }
            }
            assert!(pages > 2, "{codec:?} needs smaller pages than asked for");
            let odd = seen.pop().unwrap();
            assert_eq!(
                (odd.name.as_str(), odd.form),
                ("\u{FFFD}", ScratchNameW::Unusable)
            );
            let seen: Vec<String> = seen.into_iter().map(|entry| entry.name).collect();
            assert_eq!(seen, names.into_iter().collect::<Vec<_>>());
        }
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_is_read_in_chunks_and_refused_once_it_changed() {
    bounded(async {
        let master = Master::start().await;
        for (codec, max) in [
            (WireCodec::Json, MAX_BLOB_CHUNK_JSON),
            (WireCodec::Postcard, MAX_BLOB_CHUNK_POSTCARD),
        ] {
            let mut client = Client::paired(&master, codec).await;
            let session = session(&master, &mut client).await;
            let scratch = scratch(&master, session);
            std::fs::create_dir(scratch.join("d")).unwrap();
            let file = scratch.join("d/f");
            let text: Vec<u8> = (0..=u8::MAX).cycle().take(max + 10).collect();
            std::fs::write(&file, &text).unwrap();
            let entry = page(client.request(list(session, "d", None)).await)
                .entries
                .remove(0);
            assert_eq!(
                (entry.kind, entry.size),
                (ScratchKind::FILE, max as u64 + 10)
            );
            assert!(entry.modified_ms.is_some());

            let first = chunk(client.request(read(session, "d/f", 0, max, None)).await);
            assert_eq!((first.total_size, first.end), (max as u64 + 10, End::More));
            let next = max as u64;
            let last = chunk(
                client
                    .request(read(session, "d/f", next, max, Some(first.stamp)))
                    .await,
            );
            assert_eq!((last.stamp, last.end), (first.stamp, End::Eof));
            let whole = [first.data.into_vec(), last.data.into_vec()].concat();
            assert_eq!(whole, text);

            std::fs::write(&file, vec![0; max + 10]).unwrap();
            let changed = client
                .request(read(session, "d/f", next, max, Some(first.stamp)))
                .await;
            let ErrorDetail::PreconditionFailed { current } = detail(changed) else {
                panic!("the change is a failed precondition");
            };
            assert_eq!(
                PreconditionCurrent::from_open(&current).unwrap(),
                Some(PreconditionCurrent::FileChanged)
            );
        }
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusals_name_the_problem_and_reveal_nothing_outside() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Json).await;
        let session = session(&master, &mut client).await;
        let scratch = scratch(&master, session);
        std::fs::create_dir(scratch.join("d")).unwrap();
        std::fs::write(scratch.join("f"), "text").unwrap();
        std::os::unix::fs::symlink(&master.repo, scratch.join("repo")).unwrap();
        for (path, reason) in [
            ("../session.db", InvalidRequestReason::PATH_OUTSIDE),
            ("/etc/passwd", InvalidRequestReason::PATH_OUTSIDE),
            ("repo/.git/HEAD", InvalidRequestReason::PATH_OUTSIDE),
            ("d", InvalidRequestReason::PATH_IS_FOLDER),
            ("\u{FFFD}", InvalidRequestReason::PATH_NOT_UTF8),
        ] {
            let body = client.request(read(session, path, 0, 1, None)).await;
            assert_eq!(refused_path(body), reason, "{path}");
        }
        let listed = client.request(list(session, "f", None)).await;
        assert_eq!(refused_path(listed), InvalidRequestReason::PATH_NOT_FOLDER);
        let missing = client.request(read(session, "none", 0, 1, None)).await;
        assert_eq!(
            detail(missing),
            ErrorDetail::NotFound {
                entity: NotFoundEntity::SCRATCH_PATH
            }
        );
        // Within the postcard bound, so only the negotiated JSON bound refuses it.
        let over = read(session, "f", 0, MAX_BLOB_CHUNK_JSON + 1, None);
        assert_eq!(
            error(client.request(over).await).code,
            ErrorCode::INVALID_REQUEST
        );
        // Still usable after every refusal.
        let text = chunk(client.request(read(session, "f", 0, 9, None)).await);
        assert_eq!(text.data.as_slice(), b"text");
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scratch_is_read_while_a_turn_hangs_and_after_archiving_but_not_after_deletion() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        std::fs::write(scratch(&master, session).join("f"), "text").unwrap();
        // The actor waits for its commit, so nothing that needs it gets an answer.
        master.session_gate.close();
        let turned = client.send(turn(session, "hi"), protocol::SubId(0)).await;
        let text = chunk(client.request(read(session, "f", 0, 9, None)).await);
        assert_eq!(text.data.as_slice(), b"text");
        master.session_gate.open();
        client.reply(turned).await;
        let other = crate::session(&master, &mut client).await;
        std::fs::write(scratch(&master, other).join("f"), "other").unwrap();
        let archive = ClientBody::ArchiveSession(ArchiveSession {
            session_id: other,
            idempotency_key: key(),
        });
        client.request(archive).await;
        assert_eq!(
            page(client.request(list(other, "", None)).await)
                .entries
                .len(),
            1
        );
        let delete = ClientBody::DeleteSession(DeleteSession {
            session_id: other,
            idempotency_key: key(),
        });
        client.request(delete).await;
        for body in [list(other, "", None), read(other, "f", 0, 9, None)] {
            assert_eq!(
                detail(client.request(body).await),
                ErrorDetail::NotFound {
                    entity: NotFoundEntity::SESSION
                }
            );
        }
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_detail_names_the_folder_without_making_it() {
    bounded(async {
        let master = Master::start().await;
        for codec in [WireCodec::Json, WireCodec::Postcard] {
            let mut client = Client::paired(&master, codec).await;
            let session = session(&master, &mut client).await;
            let get = ClientBody::GetSession(GetSession {
                session_id: session,
            });
            let ServerBody::SessionDetail(detail) = client.request(get).await else {
                panic!("a detail");
            };
            let root = PathBuf::from(detail.scratch_root.expect("a UTF-8 path"));
            assert!(root.is_absolute() && !root.exists());
            assert_eq!(root, scratch(&master, session));
        }
        master.stop().await;
    })
    .await;
}
