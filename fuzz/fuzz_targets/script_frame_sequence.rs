//! Whole conversations of a hostile helper: accepted frames never start an effect
//! that is neither awaited directly nor released by its own gather.
#![no_main]

use std::collections::BTreeMap;

use agent_script::fuzzing::{CallKind, Intent, Intents};
use arbitrary::Arbitrary;
use frame_protocol::{
    BUILD_ID, CallResult, CallSite, Conversation, Endpoint, Envelope, FilePath, FileRequest,
    FileValue, Links, Message, PROTOCOL_VERSION, Phase, ScriptId, Sequence, SourceRange, TransferKind, Value,
};
use libfuzzer_sys::fuzz_target;

const SOURCE_BYTES: u32 = 64;
const SCRIPT: ScriptId = ScriptId([1; 16]);

#[derive(Arbitrary, Debug)]
enum Step {
    Call {
        call_id: u8,
        kind: bool,
        site: Site,
        start: u8,
        end: u8,
        large: bool,
    },
    Blocked {
        /// Report the true pending ids, or these.
        honest: bool,
        call_ids: Vec<u8>,
        start: u8,
        end: u8,
    },
    Answer {
        call_ids: Vec<u8>,
    },
    File {
        request_id: u8,
        start: u8,
        end: u8,
    },
    /// Answers a file request, honestly or with this id.
    FileAnswer {
        other_id: Option<u8>,
    },
    Resume,
    Terminal,
    /// Repeats the last sequence number.
    Replay,
}

#[derive(Arbitrary, Debug)]
enum Site {
    Unproven,
    Awaited,
    Gathered { start: u8, end: u8, repeats: bool },
}

struct Link {
    conversation: Conversation,
    sent: [u64; 2],
}

impl Link {
    fn send(&mut self, sender: Endpoint, message: Message) -> bool {
        let slot = usize::from(sender == Endpoint::Helper);
        let envelope = Envelope {
            script_id: SCRIPT,
            sequence: Sequence(self.sent[slot]),
            phase: self.conversation.phase(),
            message,
        };
        self.sent[slot] += 1;
        self.conversation.accept(sender, &envelope).is_ok()
    }

    fn body(&mut self, transfer_id: u64, kind: TransferKind, bytes: u32) {
        let start = Message::TransferStart {
            transfer_id,
            kind,
            total_bytes: bytes,
        };
        assert!(self.send(Endpoint::Master, start));
        let chunk = Message::TransferChunk {
            transfer_id,
            offset: 0,
            bytes: vec![b' '; bytes as usize],
            final_chunk: true,
        };
        assert!(self.send(Endpoint::Master, chunk));
        assert!(self.send(Endpoint::Helper, Message::TransferAck { transfer_id }));
    }

    /// Goes through the honest opening up to computing.
    fn open() -> Self {
        use Endpoint::{Helper, Master};
        let mut link = Self {
            conversation: Conversation::new(SCRIPT, BUILD_ID.to_owned()),
            sent: [0; 2],
        };
        let build_id = BUILD_ID.to_owned();
        let protocol = PROTOCOL_VERSION;
        assert!(link.send(Master, Message::Hello { protocol, build_id: build_id.clone() }));
        assert!(link.send(Helper, Message::HelloAck { protocol, build_id }));
        let run = Message::Run {
            source_bytes: SOURCE_BYTES,
            catalog_bytes: 1,
            max_output_bytes: 1,
            files: None,
        };
        assert!(link.send(Master, run));
        link.body(0, TransferKind::Source, SOURCE_BYTES);
        link.body(1, TransferKind::Catalog, 1);
        assert!(link.send(Helper, Message::StartupAck));
        assert!(link.send(Helper, Message::ComputeReady));
        assert!(link.send(Master, Message::ComputeStart { lease_ms: 1 }));
        link
    }
}

fn range(start: u8, end: u8) -> SourceRange {
    SourceRange {
        start: start.into(),
        end: end.into(),
    }
}

fuzz_target!(|steps: Vec<Step>| {
    let mut link = Link::open();
    let mut intents = Intents::new(64 * 1024);
    // What was really announced, kept apart from the table under test.
    let mut announced = BTreeMap::<u64, (CallKind, CallSite, SourceRange)>::new();
    let mut pending = Vec::<u64>::new();
    let mut blocked = None;
    let (mut file, mut last_file) = (None::<u64>, None::<u64>);
    for step in steps {
        let accepted = match step {
            Step::Call { call_id, kind, site, start, end, large } => {
                let kind = if kind { CallKind::Read } else { CallKind::Effect };
                let site = match site {
                    Site::Unproven => CallSite::Unproven,
                    Site::Awaited => CallSite::Awaited,
                    Site::Gathered { start, end, repeats } => CallSite::Gathered {
                        await_range: range(start, end),
                        repeats,
                    },
                };
                let (call_id, at) = (u64::from(call_id), range(start, end));
                let args = if large { "x".repeat(20_000) } else { "{}".to_owned() };
                let message = Message::Call {
                    call_id,
                    name: "tool".to_owned(),
                    args: args.clone().into_bytes(),
                    site,
                    range: at,
                };
                let accepted = link.send(Endpoint::Helper, message);
                if accepted {
                    assert!(blocked.is_none() && file.is_none(), "a suspended helper made a call");
                    assert!(announced.insert(call_id, (kind, site, at)).is_none());
                    pending.push(call_id);
                    let intent = Intent {
                        call_id,
                        name: "tool".to_owned(),
                        args,
                        site,
                        range: at,
                        kind,
                    };
                    let _refused = intents.offer(intent);
                }
                accepted
            }
            Step::Blocked { honest, call_ids, start, end } => {
                let call_ids = if honest {
                    pending.clone()
                } else {
                    call_ids.into_iter().map(u64::from).collect()
                };
                let await_range = range(start, end);
                let message = Message::Blocked { call_ids: call_ids.clone(), await_range };
                let accepted = link.send(Endpoint::Helper, message);
                if accepted {
                    assert_eq!(call_ids, pending, "a wrong id set was accepted");
                    blocked = Some(await_range);
                    intents.blocked(await_range);
                }
                accepted
            }
            Step::Answer { call_ids } => {
                let items = call_ids
                    .iter()
                    .map(|id| CallResult { call_id: (*id).into(), result: Ok(Value::None) })
                    .collect::<Vec<_>>();
                let accepted = link.send(Endpoint::Master, Message::Results { items });
                if accepted {
                    assert!(blocked.is_some() && file.is_none());
                    pending.retain(|id| !call_ids.iter().any(|answered| u64::from(*answered) == *id));
                }
                accepted
            }
            Step::File { request_id, start, end } => {
                let request_id = u64::from(request_id);
                let path = FilePath::try_new("a").expect("path");
                let request = FileRequest::Stat { path, links: Links::Follow };
                let message = Message::File { request_id, range: range(start, end), request };
                let accepted = link.send(Endpoint::Helper, message);
                if accepted {
                    assert!(blocked.is_none() && file.is_none(), "a suspended helper asked");
                    assert!(last_file.is_none_or(|last| request_id > last), "a used id");
                    (file, last_file) = (Some(request_id), Some(request_id));
                }
                accepted
            }
            Step::FileAnswer { other_id } => {
                let request_id = other_id.map(u64::from).or(file).unwrap_or_default();
                let result = Ok(FileValue::Done);
                let accepted =
                    link.send(Endpoint::Master, Message::FileResult { request_id, result });
                if accepted {
                    assert_eq!(file.take(), Some(request_id), "an answer to another request");
                }
                accepted
            }
            Step::Resume => {
                let accepted = link.send(Endpoint::Master, Message::Resume);
                if accepted {
                    assert!(file.is_none(), "resumed without the file's answer");
                    blocked = None;
                }
                accepted
            }
            Step::Terminal => {
                let status = frame_protocol::TerminalStatus::Ok;
                link.send(Endpoint::Helper, Message::Terminal { status, diagnostic: None })
            }
            Step::Replay => {
                link.sent[1] = link.sent[1].saturating_sub(1);
                assert!(!link.send(Endpoint::Helper, Message::StartupAck));
                false
            }
        };
        while let Some(started) = intents.pop() {
            let (kind, site, at) = announced[&started.call_id];
            assert_eq!((started.site, started.range), (site, at));
            if kind == CallKind::Read {
                continue;
            }
            match site {
                CallSite::Awaited => {}
                CallSite::Gathered { await_range, .. } => {
                    assert_eq!(blocked, Some(await_range), "released by another await");
                    assert!(await_range.start <= at.start && at.end <= await_range.end);
                    assert!(await_range.end <= SOURCE_BYTES);
                }
                CallSite::Unproven => panic!("an unproven effect started"),
            }
        }
        if !accepted {
            // A refused frame closes the conversation for good.
            assert!(link.conversation.is_closed());
            assert_eq!(link.conversation.phase(), Phase::End);
            return;
        }
    }
});
