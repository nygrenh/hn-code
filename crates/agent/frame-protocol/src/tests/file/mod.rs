//! File requests: encoding, bounds of hostile input, and their place in the conversation.
use crate::prelude::*;

use super::{frame, launched};

fn path(text: &str) -> FilePath {
    FilePath::try_new(text).expect("path")
}

fn range() -> SourceRange {
    SourceRange { start: 0, end: 3 }
}

fn read(request_id: u64) -> Message {
    let request = FileRequest::Read {
        path: path("src/a.rs"),
        form: FileForm::Text,
    };
    Message::File {
        request_id,
        range: range(),
        request,
    }
}

fn answer(request_id: u64) -> Message {
    let content = FileData::Text(String::from("body"));
    Message::FileResult {
        request_id,
        result: Ok(FileValue::Content(content)),
    }
}

fn state(request_id: u64) -> Message {
    Message::State {
        request_id,
        operation: StateOperation::Load,
        key: String::from("k"),
        value: None,
    }
}

fn state_answer(request_id: u64) -> Message {
    Message::StateResult {
        request_id,
        result: Ok(Value::None),
    }
}

fn entry(name: &str) -> TreeEntry {
    TreeEntry {
        name: name.to_owned(),
        kind: FileKind::File,
        is_link: false,
    }
}

fn folder(path: &str, entries: Vec<TreeEntry>) -> TreeFolder {
    TreeFolder {
        path: path.to_owned(),
        entries,
    }
}

/// `message` sent whole as a body of kind `File`.
fn round_trip(message: &Message) -> Result<Message, Error> {
    let bytes = encode_message(TransferKind::File, message, MAX_TEXT_BYTES)?;
    decode_message(TransferKind::File, &bytes, MAX_TEXT_BYTES)
}

#[test]
fn every_request_and_value_round_trips() {
    let text = || FileData::Text(String::from("é"));
    let requests = [
        FileRequest::Read {
            path: path("a"),
            form: FileForm::Bytes,
        },
        FileRequest::Stat {
            path: path("a"),
            links: Links::Keep,
        },
        FileRequest::List { path: path(".") },
        FileRequest::Scan {
            path: path("src"),
            max_depth: Some(1),
            links: Links::Follow,
        },
        FileRequest::Resolve { path: path("a/..") },
        FileRequest::Open {
            path: path("a"),
            mode: OpenMode::Truncate,
        },
        FileRequest::Write {
            path: path("/scratch/a"),
            data: text(),
        },
        FileRequest::Append {
            path: path("a"),
            data: FileData::Bytes(vec![0, 255]),
        },
        FileRequest::WriteAt {
            path: path("a"),
            offset: i64::MAX as u64,
            data: text(),
        },
        FileRequest::Mkdir {
            path: path("a"),
            parents: true,
            exist_ok: false,
        },
        FileRequest::Unlink { path: path("a") },
        FileRequest::Rename {
            from: path("a"),
            to: path("b"),
        },
        FileRequest::Rmdir { path: path("a") },
    ];
    for request in requests {
        let message = Message::File {
            request_id: 1,
            range: range(),
            request,
        };
        assert_eq!(round_trip(&message).expect("request"), message);
    }
    let tree = FileTree::try_new([
        folder("", vec![entry("src")]),
        folder("src", vec![entry("a.rs"), entry("b.rs")]),
    ])
    .expect("tree");
    let stat = FileStat {
        kind: FileKind::Folder,
        permissions: 0o755,
        size: 1,
        modified_ns: -1,
    };
    let failure = FileFailure {
        kind: FileFailureKind::Exists,
        text: String::from("'a' exists"),
    };
    let results = [
        Ok(FileValue::Content(text())),
        Ok(FileValue::Stat(stat)),
        Ok(FileValue::Names(vec![String::from("a")])),
        Ok(FileValue::Tree(tree)),
        Ok(FileValue::Path(path("/project/a"))),
        Ok(FileValue::Written(3)),
        Ok(FileValue::Done),
        Err(failure),
        Err(FileFailure {
            kind: FileFailureKind::NotUtf8,
            text: String::from("'a' is not UTF-8 text"),
        }),
    ];
    for result in results {
        let message = Message::FileResult {
            request_id: 1,
            result,
        };
        assert_eq!(round_trip(&message).expect("result"), message);
    }
}

#[test]
fn a_tree_gives_back_each_folder_with_its_entries() {
    let tree = FileTree::try_new([
        folder("", vec![entry("empty"), entry("src")]),
        folder("empty", Vec::new()),
        folder("src", vec![entry("a.rs")]),
    ])
    .expect("tree");
    assert_eq!(tree.len(), 3);
    let names: Vec<(&str, Vec<&str>)> = tree
        .folders()
        .map(|(path, entries)| {
            let names = entries.iter().map(|entry| entry.name.as_str());
            (path, names.collect())
        })
        .collect();
    let expected = [
        ("", vec!["empty", "src"]),
        ("empty", vec![]),
        ("src", vec!["a.rs"]),
    ];
    assert_eq!(names, expected);
}

#[test]
fn a_listing_is_bounded_and_names_nothing_outside_it() {
    let full = vec![entry("a"); MAX_TREE_ENTRIES];
    let tree = FileTree::try_new([folder("", full.clone())]).expect("at the limit");
    let message = Message::FileResult {
        request_id: 1,
        result: Ok(FileValue::Tree(tree)),
    };
    assert!(round_trip(&message).expect("the largest tree fits a transfer") == message);
    let over = FileTree::try_new([folder("", full), folder("a", vec![entry("b")])]);
    assert_eq!(over.unwrap_err().kind(), ErrorKind::TooLarge);
    for bad in ["", ".", "..", "a/b", "a\0b"] {
        FileTree::try_new([folder("", vec![entry(bad)])]).expect_err(bad);
        let names = Message::FileResult {
            request_id: 1,
            result: Ok(FileValue::Names(vec![bad.to_owned()])),
        };
        round_trip(&names).expect_err(bad);
    }
    for bad in ["/", "/etc", "a//b", "../a", "a/"] {
        FileTree::try_new([folder("", vec![entry("a")]), folder(bad, Vec::new())]).expect_err(bad);
    }
    let folders = [folder("", Vec::new()), folder("a", Vec::new())];
    FileTree::try_new(folders).expect_err("a folder that is no entry");
}

/// The bytes of a tree whose folders claim other entries than it has.
#[test]
fn a_hostile_tree_is_refused() {
    let tree = FileTree::try_new([folder("", vec![entry("a")])]).expect("tree");
    let honest = postcard::to_allocvec(&tree).expect("encode");
    // One folder, empty path, one entry, then the entries.
    assert!(honest.starts_with(&[1, 0, 1]));
    for claimed in [0, 2, 127] {
        let mut bytes = honest.clone();
        *bytes.get_mut(2).expect("the count") = claimed;
        let tree: FileTree = postcard::from_bytes(&bytes).expect("decodes");
        assert_eq!(tree.folders().count(), 1, "reading it never panics");
        let message = Message::FileResult {
            request_id: 1,
            result: Ok(FileValue::Tree(tree)),
        };
        round_trip(&message).expect_err("wrong count");
    }
    // A count above the limit is refused before anything is read.
    let mut bytes = vec![0];
    bytes.extend(postcard::to_allocvec(&(MAX_TREE_ENTRIES as u32 + 1)).expect("count"));
    bytes.extend([0; 64]);
    postcard::from_bytes::<FileTree>(&bytes).expect_err("too many entries");
}

#[test]
fn paths_offsets_folders_and_failures_are_bounded() {
    FilePath::try_new("a".repeat(MAX_FILE_PATH_BYTES)).expect("at the limit");
    for bad in [
        String::new(),
        String::from("a\0b"),
        "a".repeat(MAX_FILE_PATH_BYTES + 1),
    ] {
        FilePath::try_new(bad.clone()).expect_err("bad path");
        let bytes = postcard::to_allocvec(&bad).expect("encode");
        postcard::from_bytes::<FilePath>(&bytes).expect_err("a hostile path");
    }
    let write = Message::File {
        request_id: 1,
        range: range(),
        request: FileRequest::WriteAt {
            path: path("a"),
            offset: i64::MAX as u64 + 1,
            data: FileData::Bytes(Vec::new()),
        },
    };
    assert_eq!(
        round_trip(&write).unwrap_err().kind(),
        ErrorKind::InvalidRange
    );
    let failure = |bytes| Message::FileResult {
        request_id: 1,
        result: Err(FileFailure {
            kind: FileFailureKind::Other,
            text: "x".repeat(bytes),
        }),
    };
    round_trip(&failure(MAX_FILE_FAILURE_BYTES)).expect("at the limit");
    round_trip(&failure(MAX_FILE_FAILURE_BYTES + 1)).expect_err("too long");
    let run = |project: &str, scratch: &str| Message::Run {
        source_bytes: 1,
        catalog_bytes: 1,
        max_output_bytes: 1,
        files: Some(FilesStart {
            project_root: path(project),
            scratch_root: path(scratch),
            access: FileAccess::ReadOnly,
        }),
    };
    encode(&frame(0, Phase::Launch, run("/project", "/scratch"))).expect("folders");
    for (project, scratch) in [("project", "/scratch"), ("/project", "s"), ("/a", "/a")] {
        encode(&frame(0, Phase::Launch, run(project, scratch))).expect_err(project);
    }
}

#[test]
fn file_content_stays_out_of_debug_output() {
    let text = format!("{:?}", answer(1));
    assert!(!text.contains("body"), "{text}");
}

/// Sends frames after the launch until one is refused; each is `(sender, phase, message)`.
fn converse(steps: Vec<(Endpoint, Phase, Message)>) -> (Conversation, Result<(), Error>) {
    let mut conversation = launched();
    let (mut master, mut helper) = (7, 5);
    for (sender, phase, message) in steps {
        let sequence = match sender {
            Endpoint::Master => &mut master,
            Endpoint::Helper => &mut helper,
        };
        let sent = conversation.accept(sender, &frame(*sequence, phase, message));
        if sent.is_err() {
            return (conversation, sent);
        }
        *sequence += 1;
    }
    (conversation, Ok(()))
}

#[test]
fn a_file_request_suspends_the_helper_until_its_answer() {
    use Endpoint::{Helper, Master};
    use Phase::{Compute, Suspension};
    let (conversation, sent) = converse(vec![
        (Helper, Compute, read(1)),
        (Master, Suspension, answer(1)),
        (Master, Suspension, Message::Resume),
        (Helper, Compute, state(2)),
        (Master, Suspension, state_answer(2)),
        (Master, Suspension, Message::Resume),
        (Helper, Compute, read(3)),
    ]);
    sent.expect("one request at a time");
    assert_eq!(conversation.phase(), Suspension);
}

#[test]
fn a_file_request_out_of_turn_or_with_another_answer_closes_the_conversation() {
    use Endpoint::{Helper, Master};
    use Phase::{Compute, Suspension};
    let asked = (Helper, Compute, read(4));
    let results = Message::Results {
        items: vec![CallResult {
            call_id: 4,
            result: Ok(Value::None),
        }],
    };
    let mut outside = read(4);
    if let Message::File { range, .. } = &mut outside {
        range.end = 4;
    }
    let bad = [
        (
            "a second request",
            vec![asked.clone(), (Helper, Suspension, read(5))],
        ),
        (
            "another id",
            vec![asked.clone(), (Master, Suspension, answer(5))],
        ),
        (
            "a state answer",
            vec![asked.clone(), (Master, Suspension, state_answer(4))],
        ),
        (
            "a call result",
            vec![asked.clone(), (Master, Suspension, results)],
        ),
        (
            "resumed unanswered",
            vec![asked.clone(), (Master, Suspension, Message::Resume)],
        ),
        ("an answer to nothing", vec![(Master, Compute, answer(4))]),
        ("a request of the master", vec![(Master, Compute, read(4))]),
        (
            "a file answer to a state request",
            vec![(Helper, Compute, state(4)), (Master, Suspension, answer(4))],
        ),
        (
            "a used id",
            vec![
                asked,
                (Master, Suspension, answer(4)),
                (Master, Suspension, Message::Resume),
                (Helper, Compute, state(4)),
            ],
        ),
        (
            "a range outside the source",
            vec![(Helper, Compute, outside)],
        ),
    ];
    for (case, steps) in bad {
        let (conversation, sent) = converse(steps);
        sent.expect_err(case);
        assert!(conversation.is_closed(), "{case}");
    }
}

#[test]
fn a_large_body_travels_as_a_file_transfer_in_both_directions() {
    let body = vec![b'x'; MAX_FRAME_BYTES + 1];
    let request = Message::File {
        request_id: 1,
        range: range(),
        request: FileRequest::Write {
            path: path("/scratch/a"),
            data: FileData::Bytes(body.clone()),
        },
    };
    let result = Message::FileResult {
        request_id: 1,
        result: Ok(FileValue::Content(FileData::Bytes(body))),
    };
    encode(&frame(5, Phase::Compute, request.clone())).expect_err("larger than a frame");
    let mut conversation = launched();
    let sides = [
        (
            Endpoint::Helper,
            Endpoint::Master,
            5,
            7,
            Phase::Compute,
            request,
        ),
        (
            Endpoint::Master,
            Endpoint::Helper,
            8,
            10,
            Phase::Suspension,
            result,
        ),
    ];
    for (sender, other, mut own, theirs, phase, message) in sides {
        let bytes = encode_message(TransferKind::File, &message, MAX_TEXT_BYTES).expect("encode");
        let start = Message::TransferStart {
            transfer_id: 1,
            kind: TransferKind::File,
            total_bytes: bytes.len() as u32,
        };
        let mut offset = 0;
        let mut frames = vec![start];
        for chunk in bytes.chunks(MAX_CHUNK_BYTES) {
            let end = offset + chunk.len();
            frames.push(Message::TransferChunk {
                transfer_id: 1,
                offset: offset as u32,
                bytes: chunk.to_vec(),
                final_chunk: end == bytes.len(),
            });
            offset = end;
        }
        for message in frames {
            conversation
                .accept(sender, &frame(own, phase, message))
                .expect("transfer");
            own += 1;
        }
        let ack = Message::TransferAck { transfer_id: 1 };
        conversation
            .accept(other, &frame(theirs, phase, ack))
            .expect("ack");
        let reference = Message::Transferred {
            transfer_id: 1,
            kind: TransferKind::File,
        };
        conversation
            .accept_transferred(sender, &frame(own, phase, reference), message)
            .expect("the message");
    }
    assert!(!conversation.is_closed());
}
