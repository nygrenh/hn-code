//! Fake engine ports around the real helper.
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use agent::{
    BranchReads, ByteRange, CallPage, CallRow, CallState, CallableSet, CancelReason, DelegatedTool,
    FieldValue, OperationLedger, OperationSupervisor, OutputCapture, OutputHandle, OutputWrite,
    PageCursor, RangeRead, ScriptContext, ScriptOptions, ScriptOutput, ScriptPorts, ScriptResult,
    ScriptSource, ScriptStore, StoreKey, StoreOp, StoreValue, SubCallOutcome, SubCallRequest,
    SubCallStatus, SubCallTicket, SubCalls, ToolOutcome, Truncation,
    re_exports::{BoxFuture, CancellationToken, SessionId, ToolCallId, TurnId},
};
use agent_script::{ScriptTool, ScriptToolConfig, SessionOperations};
use process_tree_base::{ReaperWorker, TreeReaper};

pub const BOUND: Duration = Duration::from_secs(90);

/// How a fake child ends.
#[derive(Clone)]
pub enum Plan {
    /// Succeeds with this body after a delay.
    Ok(String, Duration),
    /// Succeeds with a truncated result whose named field says why.
    Cut(&'static str, &'static str),
    /// Ends with this status and no result.
    End(SubCallStatus),
    /// Runs until it is cancelled.
    Hang,
    /// Is refused before a child exists.
    Refuse(agent::ErrorKind),
}

pub fn ok(body: &str) -> Plan {
    Plan::Ok(body.to_owned(), Duration::ZERO)
}

type Planner = Box<dyn Fn(&str, &str) -> Plan + Send + Sync>;

pub struct Engine {
    plan: Planner,
    /// Every admitted child as `name args`, in admission order.
    pub started: Mutex<Vec<String>>,
    pub cancelled: Mutex<Option<CancelReason>>,
    cancel: CancellationToken,
    ordinal: AtomicU32,
    pub output: Mutex<String>,
    pub store: Mutex<BTreeMap<String, Vec<u8>>>,
    pub outputs: Mutex<BTreeMap<[u8; 16], Vec<u8>>>,
    /// What reads say is held; complete when unset.
    pub capture: Mutex<Option<OutputCapture>>,
}

impl Engine {
    pub fn new(plan: impl Fn(&str, &str) -> Plan + Send + Sync + 'static) -> Self {
        Self {
            plan: Box::new(plan),
            started: Mutex::default(),
            cancelled: Mutex::default(),
            cancel: CancellationToken::new(),
            ordinal: AtomicU32::new(0),
            output: Mutex::default(),
            store: Mutex::default(),
            outputs: Mutex::default(),
            capture: Mutex::default(),
        }
    }

    pub fn started(&self) -> Vec<String> {
        self.started.lock().unwrap().clone()
    }

    pub fn printed(&self) -> String {
        self.output.lock().unwrap().clone()
    }
}

impl SubCalls for Engine {
    fn submit<'a>(
        &'a self,
        request: SubCallRequest,
    ) -> BoxFuture<'a, Result<SubCallTicket, agent::Error>> {
        Box::pin(async move {
            let (name, args) = (request.name().as_str(), request.args().as_str());
            let plan = (self.plan)(name, args);
            if let Plan::Refuse(kind) = plan {
                return Err(agent::Error::new(kind, "refused"));
            }
            self.started.lock().unwrap().push(format!("{name} {args}"));
            let ordinal = self.ordinal.fetch_add(1, Ordering::SeqCst);
            let id = child(ordinal);
            let cancel = self.cancel.clone();
            let end =
                move |status, result, text| SubCallOutcome::new(id, status, result, None, text);
            let outcome = async move {
                match plan {
                    Plan::Ok(body, delay) => {
                        tokio::time::sleep(delay).await;
                        let result = ScriptResult::new(Truncation::Complete)
                            .with_field("exitCode", FieldValue::Int(0))
                            .and_then(|result| result.with_text(body))
                            .unwrap();
                        end(SubCallStatus::Ok, Some(result), "")
                    }
                    Plan::Cut(field, why) => {
                        let result = ScriptResult::new(Truncation::Truncated)
                            .with_field("matches", FieldValue::Int(0))
                            .and_then(|r| r.with_field(field, FieldValue::Text(why.to_owned())))
                            .unwrap();
                        end(SubCallStatus::Ok, Some(result), "")
                    }
                    Plan::End(status) => end(status, None, "because"),
                    Plan::Hang | Plan::Refuse(_) => {
                        cancel.cancelled().await;
                        end(SubCallStatus::Cancelled, None, "cancelled")
                    }
                }
            };
            Ok(SubCallTicket::new(
                id,
                ordinal,
                request.key(),
                Box::pin(outcome),
            ))
        })
    }

    fn cancel_all(&self, reason: CancelReason) {
        self.cancelled.lock().unwrap().get_or_insert(reason);
        self.cancel.cancel();
    }
}

impl BranchReads for Engine {
    fn read_range<'a>(
        &'a self,
        handle: OutputHandle,
        range: ByteRange,
    ) -> BoxFuture<'a, Result<RangeRead, agent::Error>> {
        let outputs = self.outputs.lock().unwrap();
        let read = outputs
            .get(handle.call_id().as_bytes())
            .map(|bytes| {
                let start = usize::try_from(range.offset()).unwrap().min(bytes.len());
                let end = (start + range.len() as usize).min(bytes.len());
                let read = RangeRead::new(bytes[start..end].to_vec(), bytes.len() as u64);
                match *self.capture.lock().unwrap() {
                    Some(capture) => read.with_capture(capture),
                    None => read,
                }
            })
            .ok_or_else(|| {
                agent::Error::new(agent::ErrorKind::InvalidRequest, "the call has no output")
            });
        Box::pin(async move { read })
    }

    fn read_calls<'a>(
        &'a self,
        parent: OutputHandle,
        cursor: Option<&'a PageCursor>,
        byte_limit: u32,
    ) -> BoxFuture<'a, Result<CallPage, agent::Error>> {
        Box::pin(async move { page(&format!("calls:{}", parent.call_id()), cursor, byte_limit) })
    }

    fn read_scripts<'a>(
        &'a self,
        turn: TurnId,
        cursor: Option<&'a PageCursor>,
        byte_limit: u32,
    ) -> BoxFuture<'a, Result<CallPage, agent::Error>> {
        Box::pin(async move { page(&format!("scripts:{turn}"), cursor, byte_limit) })
    }
}

/// A listing of two rows, one per page; its summary tells the byte limit.
fn page(
    listing: &str,
    cursor: Option<&PageCursor>,
    byte_limit: u32,
) -> Result<CallPage, agent::Error> {
    let second = cursor.is_some();
    if cursor.is_some_and(|cursor| cursor.as_str() != listing) {
        return Err(agent::Error::new(
            agent::ErrorKind::InvalidRequest,
            "the cursor does not belong to this listing",
        ));
    }
    let row = CallRow {
        call_id: child(u32::from(second)),
        turn_id: TurnId::from_bytes([7; 16]),
        ordinal: u32::from(second),
        tool: "run_command".to_owned(),
        subject: "make".to_owned(),
        state: if second {
            CallState::Running
        } else {
            CallState::Ended(SubCallStatus::Ok)
        },
        started: true,
        exit_code: (!second).then_some(3),
        summary: byte_limit.to_string(),
        duration_ms: (!second).then_some(12),
        partial_effects: false,
        capture: (!second).then(|| OutputCapture::complete(5)),
        children: None,
    };
    Ok(CallPage {
        rows: vec![row],
        total: 2,
        high_water: 2,
        next: (!second)
            .then(|| PageCursor::try_new(listing))
            .transpose()?,
    })
}

impl ScriptStore for Engine {
    fn load<'a>(
        &'a self,
        key: &'a StoreKey,
    ) -> BoxFuture<'a, Result<Option<StoreValue>, agent::Error>> {
        let value = self.store.lock().unwrap().get(key.as_str()).cloned();
        Box::pin(async move { value.map(StoreValue::try_new).transpose() })
    }

    fn stage(&self, op: StoreOp) -> Result<(), agent::Error> {
        let mut store = self.store.lock().unwrap();
        match op {
            StoreOp::Put { key, value } => {
                store.insert(key.as_str().to_owned(), value.as_bytes().to_vec());
            }
            StoreOp::Delete { key } => {
                store.remove(key.as_str());
            }
        }
        Ok(())
    }
}

impl ScriptOutput for Engine {
    fn print(&self, text: &str) -> OutputWrite {
        self.output.lock().unwrap().push_str(text);
        OutputWrite::Accepted
    }
}

pub fn child(ordinal: u32) -> ToolCallId {
    let mut bytes = [7; 16];
    bytes[..4].copy_from_slice(&ordinal.to_be_bytes());
    ToolCallId::from_bytes(bytes)
}

struct OneLedger(OperationLedger);

impl SessionOperations for OneLedger {
    fn supervisor(&self, _session: SessionId) -> Option<Arc<dyn OperationSupervisor>> {
        Some(Arc::new(self.0.clone()))
    }
}

pub struct Fixture {
    pub tool: ScriptTool,
    pub operations: OperationLedger,
    pub worker: ReaperWorker,
    pub directory: PathBuf,
}

/// The tool over `helper`, with its own working directory.
pub fn fixture_with(helper: PathBuf) -> Fixture {
    fixture_queued(helper, Duration::from_secs(60))
}

fn fixture_queued(helper: PathBuf, queue_wait: Duration) -> Fixture {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "script-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    let (reaper, worker) = TreeReaper::new();
    let operations = OperationLedger::new();
    let tool = ScriptTool::new(ScriptToolConfig {
        helper,
        directory: directory.clone(),
        reaper,
        operations: Arc::new(OneLedger(operations.clone())),
    })
    .unwrap()
    .with_queue_wait(queue_wait);
    Fixture {
        tool,
        operations,
        worker,
        directory,
    }
}

fn helper() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_hn-code-script-host"))
}

pub fn fixture() -> Fixture {
    fixture_with(helper())
}

/// A tool whose queue gives up after `wait`.
pub fn impatient(wait: Duration) -> Fixture {
    fixture_queued(helper(), wait)
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Empty by contract; a leftover file would fail this and show up in the target directory.
        std::fs::remove_dir(&self.directory).unwrap_or_default();
    }
}

pub fn callables() -> CallableSet {
    let tools = tools_workspace::WorkspaceTools::tools().unwrap();
    CallableSet::try_new(tools.iter().map(|tool| tool.descriptor().clone()).collect()).unwrap()
}

pub fn context<'a>(
    engine: &'a Engine,
    code: &str,
    options: ScriptOptions,
    cancellation: CancellationToken,
) -> ScriptContext<'a> {
    ScriptContext::new(
        SessionId::from_bytes([1; 16]),
        ToolCallId::from_bytes([2; 16]),
        ScriptSource::try_new(code).unwrap(),
        options,
        callables(),
        ScriptPorts {
            sub_calls: engine,
            reads: engine,
            store: engine,
            output: engine,
        },
        cancellation,
    )
}

/// Runs `code` to its outcome and checks that nothing physical is left.
pub async fn run_with(engine: &Engine, code: &str, options: ScriptOptions) -> ToolOutcome {
    let fixture = fixture();
    let context = context(engine, code, options, CancellationToken::new());
    let outcome = tokio::time::timeout(BOUND, fixture.tool.invoke(context))
        .await
        .expect("script ends")
        .expect("helper works");
    assert_eq!(fixture.operations.active(), 0, "{outcome:?}");
    assert_eq!(fixture.tool.available_helpers(), 2);
    outcome
}

pub async fn run(engine: &Engine, code: &str) -> ToolOutcome {
    run_with(engine, code, ScriptOptions::default()).await
}
