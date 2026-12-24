//! A temporary folder, in-memory spool and blob ports, and a call runner.
use std::{
    fs,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use agent::{
    BlobRef, BlobSink, FieldValue, OperationLedger, ToolArgs, ToolContext, ToolOutcome, ToolPorts,
    ToolRegistry, Truncation,
    re_exports::{BoxFuture, OutputProgress, OutputSpool, OutputStream},
};
use exec::{BlobDigest, SpooledOutput};
use exec_local::{LocalExecutor, LocalExecutorConfig};
use folder::{FileLimits, LocalWorkspaceHandle, WorkspaceHandle};
use hn_code_tools_workspace::WorkspaceTools;
use id_base::{SessionId, ToolCallId};
use runtime_base::{BlockingPool, BlockingPoolLimits, CancellationToken};
use serde_json::{Value, json};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A temporary `root/` plus a sibling `outside/`, removed on drop.
pub struct Fixture {
    base: PathBuf,
    pub limits: FileLimits,
    pub pool: BlockingPool,
    pub executor: LocalExecutor,
    pub blobs: MemoryBlobs,
    pub spool: MemorySpool,
    pub progress: Recorder,
    pub registry: WorkspaceTools,
    pub operations: OperationLedger,
}

impl Fixture {
    pub fn new() -> Self {
        Self::with_limits(FileLimits::DEFAULT)
    }

    pub fn with_limits(limits: FileLimits) -> Self {
        let base = std::env::temp_dir().join(format!(
            "hn-code-tools-workspace-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(base.join("root")).expect("root");
        fs::create_dir_all(base.join("outside")).expect("outside");
        fs::write(base.join("outside/secret"), "needle secret\n").expect("secret");
        let config = LocalExecutorConfig::default()
            .with_kill_grace(Duration::from_millis(200))
            .with_drain_deadline(Duration::from_millis(500));
        Self {
            base,
            limits,
            pool: pool(2, 8),
            executor: LocalExecutor::new(config).expect("executor"),
            blobs: MemoryBlobs::default(),
            spool: MemorySpool::default(),
            progress: Recorder::default(),
            registry: WorkspaceTools::try_new().expect("registry"),
            operations: OperationLedger::new(),
        }
    }

    pub fn root(&self) -> PathBuf {
        self.base.join("root")
    }

    pub fn outside(&self) -> PathBuf {
        self.base.join("outside")
    }

    pub fn write(&self, path: &str, contents: impl AsRef<[u8]>) {
        let target = self.root().join(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("parent");
        }
        fs::write(target, contents).expect("write fixture file");
    }

    pub fn read(&self, path: &str) -> String {
        fs::read_to_string(self.root().join(path)).expect("read fixture file")
    }

    pub fn local(&self) -> LocalWorkspaceHandle {
        LocalWorkspaceHandle::open(&self.root(), self.limits).expect("handle")
    }

    pub fn context(&self, cancellation: CancellationToken, deadline: Duration) -> ToolContext<'_> {
        self.context_on(Arc::new(self.local()), &self.pool, cancellation, deadline)
    }

    pub fn context_on<'a>(
        &'a self,
        workspace: Arc<dyn WorkspaceHandle>,
        pool: &'a BlockingPool,
        cancellation: CancellationToken,
        deadline: Duration,
    ) -> ToolContext<'a> {
        ToolContext::new(
            SessionId::random().expect("session id"),
            ToolCallId::random().expect("call id"),
            self.ports(workspace, pool),
            &self.spool,
            &self.progress,
            cancellation,
            Instant::now() + deadline,
        )
    }

    fn ports<'a>(
        &'a self,
        workspace: Arc<dyn WorkspaceHandle>,
        blocking: &'a BlockingPool,
    ) -> ToolPorts<'a> {
        ToolPorts {
            workspace,
            blocking,
            executor: &self.executor,
            blobs: &self.blobs,
            operations: &self.operations,
            ledger: None,
            scratch: None,
        }
    }

    /// The arguments the engine would record and run, or why the call is refused.
    pub async fn prepare(&self, name: &str, args: &str) -> Result<ToolArgs, String> {
        let tool = self.registry.get(name).expect("tool is registered");
        let ports = self.ports(Arc::new(self.local()), &self.pool);
        let args = ToolArgs::try_new(args).expect("args");
        let prepared = tool.prepare(ports, args).await;
        let prepared = prepared.map_err(|error| error.message().to_owned())?;
        assert_eq!(prepared.diff, None);
        Ok(prepared.args)
    }

    /// The result of a call as a script sees it, without its text and call id.
    ///
    /// Panics unless the result has the declared shape.
    pub fn shape(&self, name: &str, outcome: &ToolOutcome) -> Value {
        let result = outcome.result().expect("typed result");
        let tool = self.registry.get(name).expect("tool is registered");
        let signature = tool.descriptor().signature().expect("signature");
        let checked = signature.check(result);
        checked.unwrap_or_else(|error| panic!("{name}: {error}: {result:?}"));
        let common = [
            (
                "truncated".to_owned(),
                json!(result.truncation() == Truncation::Truncated),
            ),
            ("reason".to_owned(), json!(result.reason())),
        ];
        let fields = result.fields().iter();
        let fields = fields.map(|(name, value)| (name.clone(), field(value)));
        Value::Object(common.into_iter().chain(fields).collect())
    }

    /// Calls `name` and returns its [`Self::shape`].
    pub async fn data(&self, name: &str, args: &str) -> Value {
        let outcome = self.call(name, args).await;
        self.shape(name, &outcome)
    }

    /// Dispatches `name` through the registry with a 10 s deadline.
    pub async fn call(&self, name: &str, args: &str) -> ToolOutcome {
        self.call_with(
            name,
            args,
            CancellationToken::new(),
            Duration::from_secs(10),
        )
        .await
    }

    pub async fn call_with(
        &self,
        name: &str,
        args: &str,
        cancellation: CancellationToken,
        deadline: Duration,
    ) -> ToolOutcome {
        let tool = self.registry.get(name).expect("tool is registered");
        let context = self.context(cancellation, deadline);
        let args = ToolArgs::try_new(args).expect("args");
        tokio::time::timeout(Duration::from_secs(20), tool.invoke(context, args))
            .await
            .expect("tool call is bounded")
            .expect("tool call returns an outcome")
    }
}

fn field(value: &FieldValue) -> Value {
    match value {
        FieldValue::Null => Value::Null,
        FieldValue::Bool(value) => json!(value),
        FieldValue::Int(value) => json!(value),
        FieldValue::Text(value) => json!(value),
        FieldValue::List(items) => items.iter().map(field).collect(),
        FieldValue::Records(records) => {
            let row = |row: &Vec<FieldValue>| {
                let cells = records.names().iter().cloned().zip(row.iter().map(field));
                Value::Object(cells.collect())
            };
            records.rows().iter().map(row).collect()
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _cleanup = fs::remove_dir_all(&self.base);
    }
}

pub fn pool(workers: usize, queued: usize) -> BlockingPool {
    let workers = NonZeroUsize::new(workers).expect("workers");
    BlockingPool::new(BlockingPoolLimits::new(workers, queued).expect("limits"))
}

pub fn symlink(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).expect("symlink");
}

#[derive(Default)]
pub struct MemoryBlobs {
    pub stored: Mutex<Vec<Vec<u8>>>,
}

impl BlobSink for MemoryBlobs {
    fn put<'a>(
        &'a self,
        media_type: &'a str,
        bytes: Vec<u8>,
    ) -> BoxFuture<'a, Result<BlobRef, agent::Error>> {
        Box::pin(async move {
            let blob = BlobRef::try_new(BlobDigest::of(&bytes), bytes.len() as u64, media_type);
            self.stored.lock().expect("blobs").push(bytes);
            blob
        })
    }
}

#[derive(Default)]
pub struct MemorySpool {
    pub bytes: Mutex<Vec<u8>>,
    /// Makes `publish` report that the capture cap dropped output.
    pub lossy: AtomicBool,
}

impl OutputSpool for MemorySpool {
    fn append(&self, chunk: Vec<u8>) -> BoxFuture<'_, Result<(), exec::Error>> {
        Box::pin(async move {
            self.bytes.lock().expect("spool").extend(chunk);
            Ok(())
        })
    }

    fn publish(&self) -> BoxFuture<'_, Result<SpooledOutput, exec::Error>> {
        Box::pin(async move {
            let bytes = self.bytes.lock().expect("spool");
            Ok(SpooledOutput::new(
                BlobDigest::of(&bytes),
                bytes.len() as u64,
                self.lossy.load(Ordering::Relaxed),
            ))
        })
    }
}

#[derive(Default)]
pub struct Recorder {
    pub chunks: Mutex<Vec<u8>>,
}

impl OutputProgress for Recorder {
    fn output(&self, _stream: OutputStream, chunk: &[u8]) {
        self.chunks
            .lock()
            .expect("progress")
            .extend_from_slice(chunk);
    }
}

pub fn error_message(outcome: &ToolOutcome) -> String {
    match outcome.status() {
        agent::ToolStatus::Error { message } => message.clone(),
        other => panic!("expected an error outcome, got {other:?}"),
    }
}
