//! Contract of the delegated port, typed results, composition and operation supervision.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::unwrap_in_result,
    clippy::assertions_on_result_states,
    reason = "test assertions and fixtures"
)]
use std::{
    collections::BTreeMap,
    num::NonZeroUsize,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use futures_util::future::join_all;
use hn_code_agent::{
    re_exports::{BlobDigest, BlockingPool, BoxFuture, CancellationToken, SessionId, ToolCallId},
    *,
};
use runtime_base::BlockingPoolLimits;

fn name(text: &str) -> ToolName {
    ToolName::try_new(text).unwrap()
}

fn native(text: &str) -> ToolDescriptor {
    ToolDescriptor::try_new(
        name(text),
        "does a thing",
        r#"{"type":"object"}"#,
        Effect::ReadWorkspace.into(),
        ToolDeadlines::try_new(Duration::from_secs(1), Duration::from_secs(2)).unwrap(),
        OutputKind::Text,
    )
    .unwrap()
}

fn delegated() -> ToolDescriptor {
    ToolDescriptor::try_new_delegated(name("run_script"), "runs a script", r#"{"type":"object"}"#)
        .unwrap()
}

struct Plain(ToolDescriptor);

impl Tool for Plain {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.0
    }

    fn invoke<'a>(
        &'a self,
        _context: ToolContext<'a>,
        _args: ToolArgs,
    ) -> BoxFuture<'a, Result<ToolOutcome, Error>> {
        Box::pin(async { Ok(ToolOutcome::new(ToolStatus::Ok, "")) })
    }
}

/// A registry that checks nothing, so composition is what rejects.
struct RawRegistry {
    listed: Vec<ToolDescriptor>,
    tools: Vec<Plain>,
}

impl ToolRegistry for RawRegistry {
    fn descriptors(&self) -> &[ToolDescriptor] {
        &self.listed
    }

    fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.tools
            .iter()
            .find(|tool| tool.0.name().as_str() == name)
            .map(|tool| tool as &dyn Tool)
    }
}

fn raw(listed: Vec<ToolDescriptor>, implemented: Vec<ToolDescriptor>) -> Arc<dyn ToolRegistry> {
    Arc::new(RawRegistry {
        listed,
        tools: implemented.into_iter().map(Plain).collect(),
    })
}

/// A script that nobody parks.
struct AlwaysWorks;

impl ScriptWork for AlwaysWorks {
    fn hold(&self, _slot: Arc<dyn Hold>) {}

    fn rest(&self) {}

    fn resume(&self) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async { Ok(()) })
    }
}

/// Admits serially like the engine: contiguous ordinals, outcomes resolved by the test.
#[derive(Default)]
struct FakeSubCalls {
    next: AtomicU32,
    cancelled: Mutex<Vec<CancelReason>>,
    senders: Mutex<Vec<tokio::sync::oneshot::Sender<SubCallOutcome>>>,
}

impl SubCalls for FakeSubCalls {
    fn submit<'a>(
        &'a self,
        request: SubCallRequest,
    ) -> BoxFuture<'a, Result<SubCallTicket, Error>> {
        Box::pin(async move {
            if !self.cancelled.lock().unwrap().is_empty() {
                return Err(Error::new(ErrorKind::Cancelled, "admission is cut"));
            }
            let ordinal = self.next.fetch_add(1, Ordering::SeqCst);
            let call_id = ToolCallId::random().unwrap();
            let (tx, rx) = tokio::sync::oneshot::channel();
            self.senders.lock().unwrap().push(tx);
            let outcome = Box::pin(async move {
                rx.await.unwrap_or_else(|_| {
                    SubCallOutcome::new(call_id, SubCallStatus::Interrupted, None, None, "gone")
                })
            });
            Ok(SubCallTicket::new(call_id, ordinal, request.key(), outcome))
        })
    }

    fn cancel_all(&self, reason: CancelReason) {
        self.cancelled.lock().unwrap().push(reason);
    }
}

struct NoReads;

impl BranchReads for NoReads {
    fn read_range<'a>(
        &'a self,
        _handle: OutputHandle,
        _range: ByteRange,
    ) -> BoxFuture<'a, Result<RangeRead, Error>> {
        Box::pin(async { Err(Error::new(ErrorKind::InvalidRequest, "not granted")) })
    }

    fn find_calls(
        &self,
        _query: hn_code_agent::CallQuery,
    ) -> BoxFuture<'_, Result<Vec<hn_code_agent::CallRow>, Error>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn read_result(
        &self,
        _handle: hn_code_agent::OutputHandle,
    ) -> BoxFuture<'_, Result<hn_code_agent::KeptResult, Error>> {
        Box::pin(async {
            Err(Error::new(
                hn_code_agent::ErrorKind::InvalidRequest,
                "not granted",
            ))
        })
    }
}

#[derive(Default)]
struct MemoryStore(Mutex<BTreeMap<String, Vec<u8>>>);

impl ScriptStore for MemoryStore {
    fn load<'a>(&'a self, key: &'a StoreKey) -> BoxFuture<'a, Result<Option<StoreValue>, Error>> {
        Box::pin(async move {
            let found = self.0.lock().unwrap().get(key.as_str()).cloned();
            found.map(StoreValue::try_new).transpose()
        })
    }

    fn stage(&self, op: StoreOp) -> Result<(), Error> {
        let mut map = self.0.lock().unwrap();
        match op {
            StoreOp::Put { key, value } => {
                map.insert(key.as_str().to_owned(), value.as_bytes().to_vec());
            }
            StoreOp::Delete { key } => {
                map.remove(key.as_str());
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Printed(Mutex<String>);

impl ScriptOutput for Printed {
    fn print(&self, text: &str) -> OutputWrite {
        self.0.lock().unwrap().push_str(text);
        OutputWrite::Accepted
    }
}

/// Starts `count` children concurrently through the port and returns their ordinals.
struct Fanout(ToolDescriptor, usize);

impl DelegatedTool for Fanout {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.0
    }

    fn invoke<'a>(
        &'a self,
        context: ScriptContext<'a>,
    ) -> BoxFuture<'a, Result<ToolOutcome, Error>> {
        Box::pin(async move {
            let sub_calls = context.sub_calls();
            let submits = (0..self.1).map(|index| {
                let request = SubCallRequest::new(
                    name("read_file"),
                    ToolArgs::try_new("{}").unwrap(),
                    SourceSpan::try_new(0, 4).ok(),
                    CorrelationKey::new(index as u64),
                );
                sub_calls.submit(request)
            });
            let tickets: Vec<_> = join_all(submits)
                .await
                .into_iter()
                .collect::<Result<_, _>>()?;
            let ordinals: Vec<u32> = tickets.iter().map(SubCallTicket::ordinal).collect();
            context.output().print(&format!("{ordinals:?}"));
            let outcomes = join_all(tickets.into_iter().map(SubCallTicket::outcome)).await;
            let ok = outcomes
                .iter()
                .filter(|outcome| outcome.status() == SubCallStatus::Ok)
                .count();
            Ok(ToolOutcome::new(
                ToolStatus::Ok,
                format!("{ok} of {}", self.1),
            ))
        })
    }
}

fn context<'a>(
    sub_calls: &'a FakeSubCalls,
    store: &'a MemoryStore,
    printed: &'a Printed,
    callables: CallableSet,
) -> ScriptContext<'a> {
    ScriptContext::new(
        SessionId::random().unwrap(),
        ToolCallId::random().unwrap(),
        ScriptSource::try_new("print(1)").unwrap(),
        ScriptOptions::default(),
        callables,
        ScriptPorts {
            sub_calls,
            reads: &NoReads,
            store,
            output: printed,
            proposals: None,
            files: None,
            work: &AlwaysWorks,
        },
        CancellationToken::new(),
    )
}

#[tokio::test]
async fn many_children_are_admitted_concurrently_with_contiguous_ordinals() {
    const COUNT: usize = 50;
    let tool: Arc<dyn DelegatedTool> = Arc::new(Fanout(delegated(), COUNT));
    let (sub_calls, store, printed) = (
        FakeSubCalls::default(),
        MemoryStore::default(),
        Printed::default(),
    );
    let callables = CallableSet::try_new(vec![native("read_file")]).unwrap();
    let invoke = tool.invoke(context(&sub_calls, &store, &printed, callables));
    let resolver = async {
        // Resolve in reverse order: completion order is not admission order.
        loop {
            tokio::task::yield_now().await;
            if sub_calls.senders.lock().unwrap().len() == COUNT {
                break;
            }
        }
        let senders: Vec<_> = sub_calls.senders.lock().unwrap().drain(..).collect();
        for sender in senders.into_iter().rev() {
            let id = ToolCallId::random().unwrap();
            let _sent = sender.send(SubCallOutcome::new(id, SubCallStatus::Ok, None, None, ""));
        }
    };
    let (outcome, ()) = tokio::join!(invoke, resolver);
    assert_eq!(outcome.unwrap().summary(), "50 of 50");
    let ordinals: Vec<u32> = (0..COUNT as u32).collect();
    assert_eq!(*printed.0.lock().unwrap(), format!("{ordinals:?}"));
}

#[tokio::test]
async fn cancel_all_cuts_admission_and_keeps_the_first_reason() {
    let sub_calls = FakeSubCalls::default();
    sub_calls.cancel_all(CancelReason::ParentAbort);
    sub_calls.cancel_all(CancelReason::Halt);
    assert_eq!(
        *sub_calls.cancelled.lock().unwrap().first().unwrap(),
        CancelReason::ParentAbort
    );
    let request = SubCallRequest::new(
        name("read_file"),
        ToolArgs::try_new("{}").unwrap(),
        None,
        CorrelationKey::new(1),
    );
    let error = sub_calls.submit(request).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Cancelled);
}

#[tokio::test]
async fn a_lost_child_resolves_as_interrupted() {
    let sub_calls = FakeSubCalls::default();
    let request = SubCallRequest::new(
        name("read_file"),
        ToolArgs::try_new("{}").unwrap(),
        None,
        CorrelationKey::new(9),
    );
    let ticket = sub_calls.submit(request).await.unwrap();
    assert_eq!(ticket.key(), CorrelationKey::new(9));
    sub_calls.senders.lock().unwrap().clear();
    assert_eq!(ticket.outcome().await.status(), SubCallStatus::Interrupted);
}

#[tokio::test]
async fn store_stages_and_reads_back_through_the_port() {
    let store: &dyn ScriptStore = &MemoryStore::default();
    let key = StoreKey::try_new("notes").unwrap();
    assert!(store.load(&key).await.unwrap().is_none());
    store
        .stage(StoreOp::Put {
            key: key.clone(),
            value: StoreValue::try_new(b"v".to_vec()).unwrap(),
        })
        .unwrap();
    assert_eq!(store.load(&key).await.unwrap().unwrap().as_bytes(), b"v");
}

#[test]
fn composition_accepts_a_valid_pair_and_advertises_only_run_script() {
    let registry = raw(vec![native("read_file")], vec![native("read_file")]);
    let composition = ToolComposition::try_new(registry, Arc::new(Fanout(delegated(), 0))).unwrap();
    assert_eq!(composition.advertised().len(), 1);
    assert_eq!(composition.advertised()[0].name().as_str(), RUN_SCRIPT_NAME);
    assert!(matches!(
        composition.dispatch("read_file"),
        Dispatch::Native(_)
    ));
    assert!(matches!(
        composition.dispatch("run_script"),
        Dispatch::Delegated(_)
    ));
    assert!(matches!(composition.dispatch("nope"), Dispatch::Unknown));
    let callables = composition.callables(|_| true).unwrap();
    assert!(callables.get("read_file").is_some() && callables.get("run_script").is_none());
}

fn compose(registry: Arc<dyn ToolRegistry>) -> Result<ToolComposition, Error> {
    ToolComposition::try_new(registry, Arc::new(Fanout(delegated(), 0)))
}

#[test]
fn composition_rejects_duplicates_run_script_and_identity_mismatch() {
    let dup = raw(vec![native("a"), native("a")], vec![native("a")]);
    assert_eq!(compose(dup).unwrap_err().kind(), ErrorKind::InvalidRequest);
    let recursive = raw(vec![native("run_script")], vec![native("run_script")]);
    assert!(compose(recursive).is_err());
    let hidden = raw(Vec::new(), vec![native("run_script")]);
    assert!(
        compose(hidden).is_err(),
        "resolvable but unlisted run_script"
    );
    let delegated_class = raw(vec![delegated()], vec![delegated()]);
    assert!(compose(delegated_class).is_err());
    let missing = raw(vec![native("a")], Vec::new());
    assert!(compose(missing).is_err());
    let mismatch = raw(
        vec![native("a")],
        vec![
            ToolDescriptor::try_new(
                name("a"),
                "a different description",
                r#"{"type":"object"}"#,
                Effect::WriteWorkspace.into(),
                ToolDeadlines::try_new(Duration::from_secs(1), Duration::from_secs(2)).unwrap(),
                OutputKind::Text,
            )
            .unwrap(),
        ],
    );
    assert!(compose(mismatch).is_err());
}

#[test]
fn delegated_descriptor_must_be_named_run_script() {
    let error = ToolDescriptor::try_new_delegated(name("read_file"), "x", r#"{"type":"object"}"#)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRequest);
    assert_eq!(delegated().class(), ToolClass::Delegated);
    assert_eq!(delegated().deadlines(), ToolDeadlines::TURN_BUDGET);
    // A native-class tool cannot stand in for the delegated entry.
    let registry = raw(Vec::new(), Vec::new());
    let wrong = Arc::new(Fanout(native("run_script"), 0));
    assert!(ToolComposition::try_new(registry, wrong).is_err());
}

#[test]
fn the_native_registry_holds_only_ordinary_tools() {
    for descriptor in [native("run_script"), delegated()] {
        let error = StaticToolRegistry::try_new(vec![Arc::new(Plain(descriptor))]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidRequest);
    }
}

#[test]
fn callable_sets_reject_recursion_duplicates_and_overflow() {
    assert!(CallableSet::try_new(vec![native("run_script")]).is_err());
    assert!(CallableSet::try_new(vec![delegated()]).is_err());
    assert!(CallableSet::try_new(vec![native("a"), native("a")]).is_err());
    let many: Vec<_> = (0..=MAX_TOOLS_PER_REQUEST)
        .map(|index| native(&format!("t{index}")))
        .collect();
    assert!(CallableSet::try_new(many).is_err());
    assert!(
        CallableSet::try_new(Vec::new())
            .unwrap()
            .descriptors()
            .is_empty()
    );
}

#[test]
fn script_inputs_are_bounded() {
    assert!(ScriptSource::try_new("x".repeat(MAX_SCRIPT_SOURCE_BYTES)).is_ok());
    assert!(ScriptSource::try_new("x".repeat(MAX_SCRIPT_SOURCE_BYTES + 1)).is_err());
    assert!(ScriptSource::try_new("a\0b").is_err());
    assert!(!format!("{:?}", ScriptSource::try_new("secret").unwrap()).contains("secret"));
    assert!(ScriptOptions::try_new(Some(Duration::ZERO), None).is_err());
    assert!(SourceSpan::try_new(5, 4).is_err());
    assert!(ByteRange::try_new(0, 0).is_err());
    assert!(ByteRange::try_new(0, MAX_RANGE_BYTES + 1).is_err());
    assert!(ByteRange::try_new(u64::MAX, 1).is_err());
    assert!(ByteRange::try_new(u64::MAX - 1, 1).is_ok());
    assert!(StoreKey::try_new("").is_err());
    assert!(StoreKey::try_new("k".repeat(MAX_STORE_KEY_BYTES + 1)).is_err());
    assert!(StoreKey::try_new("a\nb").is_err());
    assert!(StoreValue::try_new(vec![0; MAX_STORE_VALUE_BYTES + 1]).is_err());
}

#[test]
fn outcome_diagnostics_are_cut_on_a_char_boundary() {
    let id = ToolCallId::random().unwrap();
    let long = "é".repeat(SubCallOutcome::MAX_DIAGNOSTIC_BYTES);
    let outcome = SubCallOutcome::new(id, SubCallStatus::Error, None, None, long);
    assert!(outcome.diagnostic().len() <= SubCallOutcome::MAX_DIAGNOSTIC_BYTES);
    assert!(outcome.diagnostic().chars().all(|c| c == 'é'));
    let handle = OutputHandle::grant(id);
    assert_eq!(handle.call_id(), id);
}

#[test]
fn script_results_are_bounded_typed_data() {
    let result = ScriptResult::new(Truncation::Truncated)
        .with_field("size", FieldValue::Int(3))
        .unwrap()
        .with_text("abc")
        .unwrap();
    assert_eq!(result.truncation(), Truncation::Truncated);
    assert_eq!(result.field("size"), Some(&FieldValue::Int(3)));
    assert!(matches!(result.body(), Some(ResultBody::Text(text)) if text == "abc"));
    let blob = BlobRef::try_new(BlobDigest::of(b"x"), 1, "text/plain").unwrap();
    assert!(matches!(
        ScriptResult::new(Truncation::Complete)
            .with_blob(blob)
            .body(),
        Some(ResultBody::Blob(_))
    ));
    assert!(
        ScriptResult::new(Truncation::Complete)
            .with_field("", FieldValue::Null)
            .is_err()
    );
    assert!(
        ScriptResult::new(Truncation::Complete)
            .with_field(
                "n".repeat(MAX_RESULT_FIELD_NAME_BYTES + 1),
                FieldValue::Null
            )
            .is_err()
    );
    assert!(
        ScriptResult::new(Truncation::Complete)
            .with_field(
                "t",
                FieldValue::Text("x".repeat(MAX_RESULT_FIELD_TEXT_BYTES + 1))
            )
            .is_err()
    );
    assert!(
        ScriptResult::new(Truncation::Complete)
            .with_text("x".repeat(MAX_RESULT_INLINE_BYTES + 1))
            .is_err()
    );
    let mut full = ScriptResult::new(Truncation::Complete);
    for index in 0..MAX_RESULT_FIELDS {
        full = full
            .with_field(format!("f{index}"), FieldValue::Null)
            .unwrap();
    }
    assert!(full.clone().with_field("extra", FieldValue::Null).is_err());
    assert!(
        full.with_field("f0", FieldValue::Bool(true)).is_ok(),
        "replacing is not growth"
    );
    let debug = format!(
        "{:?}",
        ScriptResult::new(Truncation::Complete)
            .with_text("secret")
            .unwrap()
    );
    assert!(!debug.contains("secret"));
}

#[test]
fn result_lists_are_kept_whole_or_refused() {
    let empty = || ScriptResult::new(Truncation::Complete);
    let text = |bytes: usize| FieldValue::Text("x".repeat(bytes));
    let ints = |count| FieldValue::List(vec![FieldValue::Int(1); count]);
    let mut records = Records::new(["path", "line"]);
    for _ in 0..MAX_RESULT_LIST_ITEMS {
        records.push(vec![text(3), FieldValue::Int(1)]).unwrap();
    }
    records.push(vec![text(3), FieldValue::Null]).unwrap_err();
    assert_eq!((records.len(), records.names().len()), (5000, 2));
    assert!(!format!("{records:?}").contains("xxx"));

    let full = empty()
        .with_field("ints", ints(MAX_RESULT_LIST_ITEMS))
        .unwrap();
    let full = full
        .with_field("rows", FieldValue::Records(records))
        .unwrap();
    assert_eq!(full.structure_bytes(), 5000 * 8 + 5000 * 11);
    let sized = full.with_text("body").unwrap();
    assert_eq!(sized.held_bytes(), sized.structure_bytes() + 4);

    let nested = FieldValue::List(vec![ints(1)]);
    for refused in [
        ints(MAX_RESULT_LIST_ITEMS + 1),
        nested,
        FieldValue::List(vec![text(MAX_RESULT_FIELD_TEXT_BYTES + 1)]),
    ] {
        assert_eq!(
            empty().with_field("x", refused).unwrap_err().kind(),
            ErrorKind::InvalidRequest
        );
    }
    let mut short = Records::new(["a"]);
    short.push(Vec::new()).unwrap_err();
    short.push(vec![ints(1)]).unwrap_err();
    assert!(short.is_empty());
    // The bound holds over all fields together.
    let half = FieldValue::List(vec![text(MAX_RESULT_STRUCTURE_BYTES / 64); 32]);
    let two = empty().with_field("a", half.clone()).unwrap();
    let two = two.with_field("b", half.clone()).unwrap();
    assert_eq!(two.structure_bytes(), MAX_RESULT_STRUCTURE_BYTES);
    two.clone().with_field("b", half).unwrap();
    two.with_field("c", FieldValue::Null).unwrap_err();
}

#[test]
fn results_say_why_and_where_data_is_missing() {
    let whole = ScriptResult::new(Truncation::Complete);
    for bad in ["", "a\nb", &"x".repeat(MAX_RESULT_REASON_BYTES + 1)] {
        whole.clone().with_reason(bad).unwrap_err();
    }
    let cut = whole.with_cut_fields().with_reason("change_limit").unwrap();
    assert_eq!(cut.reason(), Some("change_limit"));
    assert_eq!(cut.truncation(), Truncation::Truncated);
    assert_eq!(cut.body_truncation(), Truncation::Complete);
    let raw = cut.with_raw_output(RawOutput::new(9, true)).raw_output();
    assert!(raw.is_some_and(|raw| raw.total_bytes() == 9 && raw.is_lossy()));
}

#[test]
fn signatures_check_every_item_of_a_list() {
    let field =
        |name: &str, ty, presence| FieldDecl::try_new(name, ty, presence, None, "").unwrap();
    let row = vec![
        field("path", FieldType::Text, Presence::Required),
        field("size", FieldType::Int, Presence::Optional),
    ];
    let record = RecordDecl::try_new("file", row.clone()).unwrap();
    let list = |item| field("files", FieldType::List(item), Presence::Required);
    let signature =
        |item| ToolSignature::try_new(Vec::new(), vec![list(item)], BodyKind::Kept).unwrap();
    let files = signature(ItemType::Record(record));
    let check = |signature: &ToolSignature, value| {
        let result = ScriptResult::new(Truncation::Complete);
        signature.check(&result.with_field("files", value).unwrap())
    };
    let records = |names: [&str; 2], row: Vec<FieldValue>| {
        let mut records = Records::new(names);
        records.push(row).unwrap();
        FieldValue::Records(records)
    };
    let path = || FieldValue::Text("a".to_owned());
    let int = FieldValue::Int(1);
    check(&files, records(["path", "size"], vec![path(), int.clone()])).unwrap();
    check(
        &files,
        records(["path", "size"], vec![path(), FieldValue::Null]),
    )
    .unwrap();
    check(&files, FieldValue::Records(Records::new(["path", "size"]))).unwrap();
    for bad in [
        records(["size", "path"], vec![int.clone(), path()]),
        records(["path", "size"], vec![FieldValue::Null, int.clone()]),
        records(["path", "size"], vec![int.clone(), int.clone()]),
        FieldValue::List(vec![path()]),
        path(),
        FieldValue::Null,
    ] {
        check(&files, bad).unwrap_err();
    }
    check(
        &signature(ItemType::Int),
        FieldValue::List(vec![int.clone()]),
    )
    .unwrap();
    check(&signature(ItemType::Text), FieldValue::List(vec![int])).unwrap_err();
    assert_eq!(
        files.max_result_bytes(),
        MAX_RESULT_STRUCTURE_BYTES + MAX_RESULT_INLINE_BYTES
    );

    for bad in [
        Vec::new(),
        [row.clone(), row.clone()].concat(),
        vec![list(ItemType::Int)],
    ] {
        RecordDecl::try_new("file", bad).unwrap_err();
    }
    RecordDecl::try_new("", row).unwrap_err();
}

#[test]
fn an_outcome_carries_the_result_apart_from_summary_and_preview() {
    let result = ScriptResult::new(Truncation::Complete)
        .with_text("body")
        .unwrap();
    let outcome = ToolOutcome::new(ToolStatus::Ok, "summary")
        .with_preview("preview")
        .with_result(result.clone());
    assert_eq!(outcome.result(), Some(&result));
    assert_eq!(outcome.summary(), "summary");
    assert!(ToolOutcome::new(ToolStatus::Ok, "x").result().is_none());
}

#[test]
fn signatures_check_results_against_declared_output() {
    let field =
        |name, ty, presence, max| FieldDecl::try_new(name, ty, presence, max, "doc").unwrap();
    let signature = ToolSignature::try_new(
        vec![field("path", FieldType::Text, Presence::Required, None)],
        vec![
            field("size", FieldType::Int, Presence::Required, Some(10)),
            field("next", FieldType::Int, Presence::Optional, None),
        ],
        BodyKind::Text,
    )
    .unwrap();
    let ok = ScriptResult::new(Truncation::Complete)
        .with_field("size", FieldValue::Int(3))
        .unwrap()
        .with_text("x")
        .unwrap();
    signature.check(&ok).unwrap();
    let missing = ScriptResult::new(Truncation::Complete);
    let wrong_type = ScriptResult::new(Truncation::Complete)
        .with_field("size", FieldValue::Bool(true))
        .unwrap();
    let over = ScriptResult::new(Truncation::Complete)
        .with_field("size", FieldValue::Int(11))
        .unwrap();
    let extra = ok.clone().with_field("surprise", FieldValue::Null).unwrap();
    for bad in [missing, wrong_type, over, extra] {
        assert_eq!(
            signature.check(&bad).unwrap_err().kind(),
            ErrorKind::InvalidResponse
        );
    }
    let no_body = ToolSignature::try_new(Vec::new(), Vec::new(), BodyKind::None).unwrap();
    assert!(
        no_body
            .check(&ok.with_field("size", FieldValue::Null).unwrap())
            .is_err()
    );
    let twice = vec![
        field("a", FieldType::Bool, Presence::Required, None),
        field("a", FieldType::Bool, Presence::Required, None),
    ];
    assert!(ToolSignature::try_new(twice, Vec::new(), BodyKind::None).is_err());
    let descriptor = native("read_file").with_signature(no_body);
    assert!(descriptor.signature().is_some());
}

fn request(
    ledger: &OperationLedger,
    cancellation: CancellationToken,
    deadline: Instant,
) -> Result<OperationGuard, Error> {
    ledger.begin(OperationRequest {
        call_id: ToolCallId::random().unwrap(),
        kind: OperationKind::Blocking,
        task: "test",
        cancellation,
        deadline,
    })
}

#[test]
fn operation_guards_report_once_and_check_entry() {
    let ledger = OperationLedger::new();
    let later = Instant::now() + Duration::from_secs(60);
    let guard = request(&ledger, CancellationToken::new(), later).unwrap();
    assert_eq!((ledger.active(), guard.enter()), (1, Entry::Proceed));
    guard.finish(OperationEnd::Completed);
    assert_eq!(
        (ledger.active(), ledger.ended(OperationEnd::Completed)),
        (0, 1)
    );
    let dropped = request(&ledger, CancellationToken::new(), later).unwrap();
    drop(dropped);
    assert_eq!(ledger.ended(OperationEnd::Dropped), 1);
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = request(&ledger, token, later).unwrap();
    assert_eq!(cancelled.enter(), Entry::Cancelled);
    let expired = request(&ledger, CancellationToken::new(), Instant::now()).unwrap();
    assert_eq!(expired.enter(), Entry::DeadlineExpired);
    ledger.fence();
    let error = request(&ledger, CancellationToken::new(), later).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Cancelled);
}

#[tokio::test]
async fn physical_work_stays_registered_after_its_invocation_is_dropped() {
    let ledger = OperationLedger::new();
    let pool =
        BlockingPool::new(BlockingPoolLimits::new(NonZeroUsize::new(1).unwrap(), 1).unwrap());
    let guard = request(
        &ledger,
        CancellationToken::new(),
        Instant::now() + Duration::from_secs(60),
    )
    .unwrap();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let invocation = tokio::spawn({
        let pool = pool.clone();
        async move {
            pool.run("work", move || {
                assert_eq!(guard.enter(), Entry::Proceed);
                let _sent = started_tx.send(());
                let _released = release_rx.recv();
                guard.finish(OperationEnd::Completed);
            })
            .await
        }
    });
    started_rx.await.unwrap();
    invocation.abort();
    let _joined = invocation.await;
    assert_eq!(ledger.active(), 1, "the job still owns the operation");
    release_tx.send(()).unwrap();
    pool.shutdown(Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(
        (ledger.active(), ledger.ended(OperationEnd::Completed)),
        (0, 1)
    );
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn DelegatedTool>();
    assert_send_sync::<dyn SubCalls>();
    assert_send_sync::<dyn BranchReads>();
    assert_send_sync::<dyn ScriptStore>();
    assert_send_sync::<dyn ScriptOutput>();
    assert_send_sync::<dyn OperationSupervisor>();
    assert_send_sync::<ScriptContext<'static>>();
    assert_send_sync::<ScriptPorts<'static>>();
    assert_send_sync::<CallableSet>();
    assert_send_sync::<ScriptResult>();
    assert_send_sync::<ToolSignature>();
    assert_send_sync::<ToolComposition>();
    assert_send_sync::<SubCallRequest>();
    assert_send_sync::<SubCallOutcome>();
    assert_send_sync::<ScriptResult>();
};
