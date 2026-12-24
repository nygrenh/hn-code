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
    BranchReads, ByteRange, CallQuery, CallRow, CallState, CallableSet, CancelReason,
    DelegatedTool, Hold, KeptResult, OperationLedger, OperationSupervisor, OutputCapture,
    OutputHandle, OutputWrite, RangeRead, ScriptContext, ScriptFiles, ScriptOptions, ScriptOutput,
    ScriptPorts, ScriptProposals, ScriptResult, ScriptSource, ScriptStore, ScriptWork, StoreKey,
    StoreOp, StoreValue, SubCallOutcome, SubCallRequest, SubCallStatus, SubCallTicket, SubCalls,
    ToolOutcome,
    re_exports::{BoxFuture, CancellationToken, SessionId, ToolCallId},
};
use agent_script::{ScriptTool, ScriptToolConfig, SessionOperations};
use process_tree_base::{ReaperWorker, TreeReaper};

use crate::{files::world::World, shapes};

/// The plan bound of the engine.
pub const MAX_PLAN: usize = 24_576;
pub const BOUND: Duration = Duration::from_secs(90);

/// How a fake child ends.
#[derive(Clone)]
pub enum Plan {
    /// Succeeds with this body after a delay.
    Ok(String, Duration),
    /// Succeeds with an empty result that was truncated for this reason.
    Cut(&'static str),
    /// Succeeds with this result.
    Data(ScriptResult),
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
    /// The token of the running script, which fires when the script closes its calls.
    script: Mutex<CancellationToken>,
    ordinal: AtomicU32,
    pub output: Mutex<String>,
    pub store: Mutex<BTreeMap<String, Vec<u8>>>,
    pub outputs: Mutex<BTreeMap<[u8; 16], Vec<u8>>>,
    /// Texts of the calls this script made.
    pub texts: Mutex<BTreeMap<[u8; 16], Vec<u8>>>,
    /// How long each read of a text takes.
    pub read_delay: Mutex<Duration>,
    /// Earlier calls, newest first.
    pub calls: Mutex<Vec<(CallRow, KeptResult)>>,
    /// What reads say is held; complete when unset.
    pub capture: Mutex<Option<OutputCapture>>,
    /// Whether scripts may propose a plan.
    pub plan_mode: bool,
    /// The files of the script, if it has any.
    pub files: Option<World>,
    /// Proposed plans, as title and text.
    pub plans: Mutex<Vec<(String, String)>>,
    /// Whether every wait of the script is one for a person.
    parks: bool,
    slot: Mutex<Option<Arc<dyn Hold>>>,
}

impl Engine {
    pub fn new(plan: impl Fn(&str, &str) -> Plan + Send + Sync + 'static) -> Self {
        Self {
            plan: Box::new(plan),
            started: Mutex::default(),
            cancelled: Mutex::default(),
            cancel: CancellationToken::new(),
            script: Mutex::default(),
            ordinal: AtomicU32::new(0),
            output: Mutex::default(),
            store: Mutex::default(),
            outputs: Mutex::default(),
            texts: Mutex::default(),
            read_delay: Mutex::default(),
            calls: Mutex::default(),
            capture: Mutex::default(),
            plan_mode: false,
            files: None,
            plans: Mutex::default(),
            parks: false,
            slot: Mutex::default(),
        }
    }

    /// Parks the script whenever it only waits for its calls.
    pub fn parking(mut self) -> Self {
        self.parks = true;
        self
    }

    /// Gives scripts file access to `files`.
    pub fn with_files(mut self, files: World) -> Self {
        self.files = Some(files);
        self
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
            let shaped = match &plan {
                Plan::Ok(body, _) => shapes::whole(name, args, body),
                Plan::Cut(reason) => shapes::cut(name, args, reason),
                Plan::Data(result) => result.clone(),
                _ => shapes::whole(name, args, ""),
            };
            if let Some(agent::ResultBody::Text(text)) = shaped.body() {
                let text = text.clone().into_bytes();
                self.texts.lock().unwrap().insert(*id.as_bytes(), text);
            }
            let outcome = async move {
                match plan {
                    Plan::Ok(_, delay) => {
                        tokio::time::sleep(delay).await;
                        end(SubCallStatus::Ok, Some(shaped), "")
                    }
                    Plan::Cut(_) | Plan::Data(_) => end(SubCallStatus::Ok, Some(shaped), ""),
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
        self.script.lock().unwrap().cancel();
    }
}

impl BranchReads for Engine {
    fn read_range<'a>(
        &'a self,
        handle: OutputHandle,
        range: ByteRange,
    ) -> BoxFuture<'a, Result<RangeRead, agent::Error>> {
        let outputs = self.outputs.lock().unwrap();
        let texts = self.texts.lock().unwrap();
        let id = handle.call_id();
        let read = outputs
            .get(id.as_bytes())
            .or_else(|| texts.get(id.as_bytes()))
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
        let delay = *self.read_delay.lock().unwrap();
        Box::pin(async move {
            tokio::time::sleep(delay).await;
            read
        })
    }

    fn find_calls(&self, query: CallQuery) -> BoxFuture<'_, Result<Vec<CallRow>, agent::Error>> {
        let outputs = self.outputs.lock().unwrap();
        let calls = self.calls.lock().unwrap();
        let bare = outputs
            .keys()
            .map(|id| row(ToolCallId::from_bytes(*id), "run_command"))
            .filter(|bare| calls.iter().all(|(row, _)| row.call_id != bare.call_id));
        let rows = calls
            .iter()
            .map(|(row, _)| row.clone())
            .chain(bare)
            .filter(|row| {
                query.id.is_none_or(|id| {
                    let (first, last) = id.range();
                    (first..=last).contains(&row.call_id)
                }) && query.tool.as_ref().is_none_or(|tool| *tool == row.tool)
                    && query.script.is_none_or(|script| row.script == Some(script))
                    && query
                        .contains
                        .as_ref()
                        .is_none_or(|text| row.subject.contains(text.as_str()))
            })
            .take(query.limit as usize)
            .collect();
        Box::pin(async move { Ok(rows) })
    }

    fn read_result(&self, handle: OutputHandle) -> BoxFuture<'_, Result<KeptResult, agent::Error>> {
        let calls = self.calls.lock().unwrap();
        let kept = calls
            .iter()
            .find(|(row, _)| row.call_id == handle.call_id())
            .map(|(_, kept)| kept.clone())
            .ok_or_else(|| {
                agent::Error::new(agent::ErrorKind::InvalidRequest, "no call has this id")
            });
        Box::pin(async move { kept })
    }
}

/// The row of a call that succeeded in this turn.
pub fn row(call_id: ToolCallId, tool: &str) -> CallRow {
    CallRow {
        call_id,
        script: Some(child(99)),
        tool: tool.to_owned(),
        subject: "make".to_owned(),
        state: CallState::Ended(SubCallStatus::Ok),
        started: true,
        exit_code: Some(0),
        partial_effects: false,
        kept_bytes: 5,
        age: Some(Duration::from_secs(250)),
        changes_since: 0,
        this_turn: true,
    }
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

/// Parks the script whenever it only waits for calls, as the engine does for approvals.
impl ScriptWork for Engine {
    fn hold(&self, slot: Arc<dyn Hold>) {
        *self.slot.lock().unwrap() = Some(slot);
    }

    fn rest(&self) {
        if self.parks
            && let Some(slot) = &*self.slot.lock().unwrap()
        {
            slot.give_back();
        }
    }

    fn resume(&self) -> BoxFuture<'_, Result<(), agent::Error>> {
        let slot = self.slot.lock().unwrap().clone();
        Box::pin(async move {
            match slot {
                Some(slot) => slot.take().await,
                None => Ok(()),
            }
        })
    }
}

impl ScriptProposals for Engine {
    fn max_plan_bytes(&self) -> usize {
        MAX_PLAN
    }

    fn propose(&self, title: &str, plan: &str) -> Result<(), agent::Error> {
        let mut plans = self.plans.lock().unwrap();
        plans.push((title.to_owned(), plan.to_owned()));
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
    fixture_built(helper, |tool| tool.with_queue_wait(queue_wait))
}

fn fixture_built(helper: PathBuf, build: impl FnOnce(ScriptTool) -> ScriptTool) -> Fixture {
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
    .unwrap();
    let tool = build(tool);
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

/// A tool that lets at most `open` helpers exist.
pub fn crowded(open: usize) -> Fixture {
    fixture_built(helper(), |tool| tool.with_open_helpers(open))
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

/// What a mode that refuses changes and commands leaves callable.
pub fn read_only() -> CallableSet {
    let all = callables().descriptors().to_vec();
    let reads = all
        .iter()
        .filter(|tool| tool.effects() == agent::Effect::ReadWorkspace.into())
        .cloned()
        .collect();
    CallableSet::try_new(reads).unwrap().with_known(all)
}

pub fn context<'a>(
    engine: &'a Engine,
    code: &str,
    options: ScriptOptions,
    cancellation: CancellationToken,
) -> ScriptContext<'a> {
    context_with(engine, code, options, cancellation, callables())
}

fn context_with<'a>(
    engine: &'a Engine,
    code: &str,
    options: ScriptOptions,
    cancellation: CancellationToken,
    callables: CallableSet,
) -> ScriptContext<'a> {
    ScriptContext::new(
        SessionId::from_bytes([1; 16]),
        ToolCallId::from_bytes([2; 16]),
        ScriptSource::try_new(code).unwrap(),
        options,
        callables,
        ScriptPorts {
            sub_calls: engine,
            reads: engine,
            store: engine,
            output: engine,
            proposals: if engine.plan_mode { Some(engine) } else { None },
            files: engine.files.as_ref().map(|files| files as &dyn ScriptFiles),
            work: engine,
        },
        cancellation,
    )
}

/// Runs `code` to its outcome and checks that nothing physical is left.
pub async fn run_with(engine: &Engine, code: &str, options: ScriptOptions) -> ToolOutcome {
    run_allowed(engine, code, options, callables()).await
}

/// As [`run_with`], for a script that may call only `callables`.
pub async fn run_allowed(
    engine: &Engine,
    code: &str,
    options: ScriptOptions,
    callables: CallableSet,
) -> ToolOutcome {
    let fixture = fixture();
    let cancellation = CancellationToken::new();
    *engine.script.lock().unwrap() = cancellation.clone();
    let context = context_with(engine, code, options, cancellation, callables);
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
