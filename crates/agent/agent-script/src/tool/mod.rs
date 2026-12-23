//! `run_script`: the delegated tool on top of the helper process.
use crate::prelude::*;

use std::{
    fmt,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use agent::{
    DelegatedTool, MAX_SCRIPT_OUTPUT_BYTES, MAX_SCRIPT_TIMEOUT, OperationEnd, OperationKind,
    OperationRequest, OperationSupervisor, RUN_SCRIPT_NAME, ScriptContext, ScriptReport, ToolName,
    ToolOutcome, ToolStatus,
    re_exports::{BoxFuture, SessionId},
};
use frame_protocol::ScriptId;
use process_tree_base::{ClosedNotice, TreeReaper, TreeWatch};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::{
    catalog::ScriptCatalog,
    host::{self, StderrTail},
    prompt, render,
    run::{Finished, Limits, Run, Stop},
    wire::Wire,
};

/// How many helpers run at once in one master.
const HELPERS: usize = 2;
/// How long a script waits for a free helper.
const QUEUE_WAIT: Duration = Duration::from_secs(60);
const STARTUP: Duration = Duration::from_secs(60);
const CHECK: Duration = Duration::from_secs(60);
const DEFAULT_COMPUTE: Duration = Duration::from_secs(30);
const COMPUTE_GRACE: Duration = Duration::from_secs(2);
const DRAIN: Duration = Duration::from_secs(30);
/// Longest effect name a report shows, in bytes.
const MAX_REPORT_NAME: usize = 64;

/// Finds the physical operation supervisor of a session.
///
/// The helper is registered there as a process operation of the `run_script`
/// call. Its guard finishes only when the helper is reaped and its process tree
/// is empty, also when the invocation was dropped.
pub trait SessionOperations: Send + Sync {
    /// Returns the supervisor of `session`, or `None` when it is closed.
    ///
    /// Must not block. A script of a session without one does not start.
    fn supervisor(&self, session: SessionId) -> Option<Arc<dyn OperationSupervisor>>;
}

/// Where the helper is and who supervises it.
#[derive(Clone)]
pub struct ScriptToolConfig {
    /// The helper executable, normally [`crate::sibling_helper`].
    pub helper: PathBuf,
    /// An empty directory for the helper; created for this user only.
    pub directory: PathBuf,
    /// Takes over helpers of dropped invocations; its worker must run.
    pub reaper: TreeReaper,
    /// Registers each helper with its session.
    pub operations: Arc<dyn SessionOperations>,
}

impl fmt::Debug for ScriptToolConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ScriptToolConfig")
            .field("helper", &self.helper)
            .field("directory", &self.directory)
            .field("reaper", &self.reaper)
            .finish_non_exhaustive()
    }
}

/// Runs model-written Python in a fresh helper process per script.
///
/// At most two helpers run at once per value, over all sessions and in arrival
/// order; the permit of a helper is held until its process tree is gone. To shut
/// down, end the invocations and then drain the worker of the configured reaper.
#[derive(Debug)]
pub struct ScriptTool {
    descriptor: ToolDescriptor,
    config: ScriptToolConfig,
    helpers: Arc<Semaphore>,
    queue_wait: Duration,
}

impl ScriptTool {
    /// Creates the tool. Nothing is started or checked on disk.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidTool`] if the built-in descriptor is rejected.
    pub fn new(config: ScriptToolConfig) -> Result<Self, Error> {
        let descriptor = ToolName::try_new(RUN_SCRIPT_NAME)
            .and_then(|name| {
                ToolDescriptor::try_new_delegated(name, prompt::DESCRIPTION, prompt::INPUT_SCHEMA)
            })
            .map_err(|error| script_err!(InvalidTool, "the script descriptor is invalid", error))?;
        Ok(Self {
            descriptor,
            config,
            helpers: Arc::new(Semaphore::new(HELPERS)),
            queue_wait: QUEUE_WAIT,
        })
    }

    /// Waits at most `wait` for a free helper instead of 60 seconds.
    #[must_use]
    pub const fn with_queue_wait(mut self, wait: Duration) -> Self {
        self.queue_wait = wait;
        self
    }

    /// Returns how many scripts could start now.
    pub fn available_helpers(&self) -> usize {
        self.helpers.available_permits()
    }

    /// Waits in line for a helper; `Err` is the outcome of a script that never ran.
    async fn admit(
        &self,
        context: &ScriptContext<'_>,
    ) -> Result<OwnedSemaphorePermit, Box<ToolOutcome>> {
        let waited = Instant::now();
        tokio::select! {
            biased;
            () = context.cancellation().cancelled() => {
                Err(Box::new(ToolOutcome::new(ToolStatus::Cancelled, "")))
            }
            permit = Arc::clone(&self.helpers).acquire_owned() => permit.map_err(|_closed| Box::new(busy(waited))),
            () = tokio::time::sleep(self.queue_wait) => Err(Box::new(busy(waited))),
        }
    }

    /// Registers the helper with its session and returns the watch that owns it.
    fn watch(
        &self,
        context: &ScriptContext<'_>,
        permit: OwnedSemaphorePermit,
    ) -> Result<(TreeWatch, ClosedNotice), agent::Error> {
        let supervisor = self
            .config
            .operations
            .supervisor(context.session_id())
            .ok_or_else(|| {
                agent::Error::new(agent::ErrorKind::Cancelled, "the session is closed")
            })?;
        let guard = supervisor.begin(OperationRequest {
            call_id: context.call_id(),
            kind: OperationKind::Process,
            task: "script-host",
            cancellation: context.cancellation().clone(),
            deadline: Instant::now() + STARTUP,
        })?;
        // Dropped unfinished, as when the reaper is aborted, the guard keeps the session fenced.
        let guard = Mutex::new(Some(guard));
        let closed: ClosedNotice = Arc::new(move || {
            let guard = guard.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(guard) = guard {
                guard.finish(OperationEnd::Completed);
            }
            true
        });
        let mut watch = TreeWatch::new(Some(self.config.reaper.clone()), Some(Arc::clone(&closed)));
        watch.hold(permit);
        Ok((watch, closed))
    }

    async fn run(&self, context: ScriptContext<'_>) -> Result<ToolOutcome, agent::Error> {
        let catalog = ScriptCatalog::new(context.callables());
        let permit = match self.admit(&context).await {
            Ok(permit) => permit,
            Err(outcome) => return Ok(*outcome),
        };
        let (mut watch, closed) = match self.watch(&context, permit) {
            Ok(watch) => watch,
            Err(error) if error.kind() == agent::ErrorKind::Cancelled => {
                return Ok(ToolOutcome::new(ToolStatus::Cancelled, ""));
            }
            Err(error) => return Err(error),
        };
        let launched = host::launch(&mut watch, &self.config.helper, &self.config.directory).await;
        let pipes = match launched {
            Ok(pipes) => pipes,
            Err(error) => {
                finish_helper(watch, &closed, false).await;
                return Err(unusable(error));
            }
        };
        let script = ScriptId(*context.call_id().as_bytes());
        let stderr = StderrTail::default();
        let mut run = Run::new(
            Wire::new(pipes.stdout, pipes.stdin, script),
            &context,
            &catalog,
            limits(&context),
        );
        let driven = tokio::select! {
            driven = run.drive() => driven,
            never = stderr.drain(pipes.stderr) => match never {},
        };
        let stop = match driven {
            Ok(stop) => stop,
            Err(error) => {
                finish_helper(watch, &closed, false).await;
                tracing::error!(stderr = %stderr.text(), "script helper failed to start");
                return Err(unusable(error));
            }
        };
        let done = matches!(stop, Stop::Complete | Stop::Raised(_));
        // The helper goes first: it cannot use results of the closing children.
        let exit = finish_helper(watch, &closed, done).await;
        let stop = match stop {
            Stop::Lost => {
                tracing::warn!(?exit, stderr = %stderr.text(), "script helper stopped early");
                Stop::Failed(host::explain(exit).to_owned())
            }
            stop => stop,
        };
        let finished = run.close(stop).await;
        let outcome = render::outcome(context.source().as_str(), catalog.names(), &finished);
        Ok(outcome.with_script_report(report(&finished)?))
    }
}

/// Ends the helper and reports its operation finished once it is really gone.
async fn finish_helper(
    watch: TreeWatch,
    closed: &ClosedNotice,
    done: bool,
) -> Option<std::process::ExitStatus> {
    let (gone, exit) = host::end(watch, done).await;
    if gone {
        closed();
    }
    exit
}

fn limits(context: &ScriptContext<'_>) -> Limits {
    let options = context.options();
    Limits {
        startup: STARTUP,
        check: CHECK,
        compute: options
            .timeout()
            .unwrap_or(DEFAULT_COMPUTE)
            .min(MAX_SCRIPT_TIMEOUT),
        grace: COMPUTE_GRACE,
        drain: DRAIN,
        output_bytes: options
            .max_output_bytes()
            .unwrap_or(MAX_SCRIPT_OUTPUT_BYTES),
    }
}

fn busy(since: Instant) -> ToolOutcome {
    let text = format!(
        "all script helpers were busy for {} seconds; no call ran, try again",
        since.elapsed().as_secs()
    );
    ToolOutcome::new(
        ToolStatus::Error {
            message: text.clone(),
        },
        text,
    )
}

fn report(finished: &Finished) -> Result<ScriptReport, agent::Error> {
    let names = finished
        .unstarted
        .iter()
        .take(4)
        .map(|name| {
            let end = name.floor_char_boundary(MAX_REPORT_NAME);
            name.get(..end).unwrap_or_default().to_owned()
        })
        .collect();
    ScriptReport::try_new(
        finished.undelivered,
        finished.unconsumed_reads,
        u32::try_from(finished.unstarted.len()).unwrap_or(u32::MAX),
        names,
    )
}

/// Reports a helper no model can fix; it ends the turn.
fn unusable(error: Error) -> agent::Error {
    agent::Error::new_with_source(
        agent::ErrorKind::Internal,
        "the script helper is missing or does not match; reinstall hn-code and restart the master",
        Some(Box::new(error)),
    )
}

impl DelegatedTool for ScriptTool {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.descriptor
    }

    fn prompt_fragment(&self, callables: &CallableSet) -> Result<String, agent::Error> {
        Ok(prompt::fragment(&ScriptCatalog::new(callables)))
    }

    fn invoke<'a>(
        &'a self,
        context: ScriptContext<'a>,
    ) -> BoxFuture<'a, Result<ToolOutcome, agent::Error>> {
        Box::pin(self.run(context))
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ScriptTool>();
    assert_send_sync::<ScriptToolConfig>();
};
