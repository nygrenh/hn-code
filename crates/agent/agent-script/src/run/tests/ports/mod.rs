//! Engine ports that record what reaches them.
use crate::prelude::*;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use agent::{
    BranchReads, ByteRange, CancelReason, Effect, Hold, OutputHandle, OutputKind, OutputWrite,
    RangeRead, ScriptOptions, ScriptOutput, ScriptPorts, ScriptResult, ScriptSource, ScriptStore,
    ScriptWork, StoreKey, StoreOp, StoreValue, SubCallOutcome, SubCallRequest, SubCallStatus,
    SubCallTicket, SubCalls, ToolDeadlines, ToolName, Truncation,
    re_exports::{BoxFuture, CancellationToken, SessionId, ToolCallId},
};

use tokio::sync::Semaphore;

#[derive(Default)]
pub(super) struct Ports {
    /// How long each child runs.
    pub(super) delay: Duration,
    pub(super) admitted: Mutex<Vec<String>>,
    pub(super) cancelled: Mutex<Option<CancelReason>>,
    pub(super) token: Arc<CancellationToken>,
    /// The script's file access, if it has any.
    pub(super) files: Option<super::files::Files>,
    /// What the script said about its work, in order.
    pub(super) work: Mutex<Vec<Said>>,
    /// The script may go on only with a permit, when set.
    pub(super) gate: Option<Semaphore>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Said {
    Rests,
    GoesOn,
}

impl ScriptWork for Ports {
    fn hold(&self, _slot: Arc<dyn Hold>) {}

    fn rest(&self) {
        self.work.lock().unwrap().push(Said::Rests);
    }

    fn resume(&self) -> BoxFuture<'_, Result<(), agent::Error>> {
        Box::pin(async {
            if let Some(gate) = &self.gate {
                gate.acquire().await.unwrap().forget();
            }
            self.work.lock().unwrap().push(Said::GoesOn);
            Ok(())
        })
    }
}

impl SubCalls for Ports {
    fn submit<'a>(
        &'a self,
        request: SubCallRequest,
    ) -> BoxFuture<'a, Result<SubCallTicket, agent::Error>> {
        let name = request.name().as_str().to_owned();
        self.admitted.lock().unwrap().push(name);
        let id = ToolCallId::from_bytes([3; 16]);
        let (delay, token) = (self.delay, Arc::clone(&self.token));
        let outcome = async move {
            let result = Some(ScriptResult::new(Truncation::Complete));
            tokio::select! {
                () = tokio::time::sleep(delay) => {
                    SubCallOutcome::new(id, SubCallStatus::Ok, result, None, "")
                }
                () = token.cancelled() => {
                    SubCallOutcome::new(id, SubCallStatus::Cancelled, None, None, "")
                }
            }
        };
        let ticket = SubCallTicket::new(id, 0, request.key(), Box::pin(outcome));
        Box::pin(async move { Ok(ticket) })
    }

    fn cancel_all(&self, reason: CancelReason) {
        self.cancelled.lock().unwrap().get_or_insert(reason);
        self.token.cancel();
    }
}

impl BranchReads for Ports {
    fn read_range<'a>(
        &'a self,
        _handle: OutputHandle,
        _range: ByteRange,
    ) -> BoxFuture<'a, Result<RangeRead, agent::Error>> {
        Box::pin(async { Ok(RangeRead::new(Vec::new(), 0)) })
    }

    fn find_calls(
        &self,
        _query: agent::CallQuery,
    ) -> BoxFuture<'_, Result<Vec<agent::CallRow>, agent::Error>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn read_result(
        &self,
        _handle: agent::OutputHandle,
    ) -> BoxFuture<'_, Result<agent::KeptResult, agent::Error>> {
        Box::pin(async {
            Err(agent::Error::new(
                agent::ErrorKind::InvalidRequest,
                "not granted",
            ))
        })
    }
}

impl ScriptStore for Ports {
    fn load<'a>(
        &'a self,
        _key: &'a StoreKey,
    ) -> BoxFuture<'a, Result<Option<StoreValue>, agent::Error>> {
        Box::pin(async { Ok(None) })
    }

    fn stage(&self, _op: StoreOp) -> Result<(), agent::Error> {
        Ok(())
    }
}

impl ScriptOutput for Ports {
    fn print(&self, _text: &str) -> OutputWrite {
        OutputWrite::Accepted
    }
}

pub(super) fn tool(name: &str, effect: Effect) -> ToolDescriptor {
    ToolDescriptor::try_new(
        ToolName::try_new(name).unwrap(),
        "does it",
        r#"{"type":"object"}"#,
        effect.into(),
        ToolDeadlines::try_new(Duration::from_secs(1), Duration::from_secs(1)).unwrap(),
        OutputKind::Text,
    )
    .unwrap()
}

pub(super) fn context<'a>(ports: &'a Ports, source: &str) -> agent::ScriptContext<'a> {
    let tools = vec![
        tool("look", Effect::ReadWorkspace),
        tool("change", Effect::WriteWorkspace),
        tool("write", Effect::WriteWorkspace),
    ];
    agent::ScriptContext::new(
        SessionId::from_bytes([1; 16]),
        ToolCallId::from_bytes([2; 16]),
        ScriptSource::try_new(source).unwrap(),
        ScriptOptions::default(),
        CallableSet::try_new(tools).unwrap(),
        ScriptPorts {
            sub_calls: ports,
            reads: ports,
            store: ports,
            output: ports,
            proposals: None,
            files: ports.files.as_ref().map(|files| files as _),
            work: ports,
        },
        CancellationToken::new(),
    )
}
