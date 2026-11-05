use crate::prelude::*;

use id_base::Id;
use protocol::{Frame, Message, ToolApprovalOutcome, ToolApprovalRequest, ToolApprovalResponse};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const MAX_SUBSCRIBERS: usize = 64;
const MAX_PENDING_BYTES: usize = 48 * 1024;

#[derive(Default)]
pub(crate) struct ApprovalRegistry {
    inner: Mutex<ApprovalState>,
}
#[derive(Default)]
struct ApprovalState {
    pending: HashMap<Id, PendingApproval>,
    subscribers: HashMap<Id, tokio::sync::mpsc::Sender<Frame>>,
}
struct PendingApproval {
    request: ToolApprovalRequest,
    deadline: Instant,
    encoded_bytes: usize,
    sender: Option<tokio::sync::oneshot::Sender<ToolApprovalOutcome>>,
}

pub(crate) struct ApprovalSubscription {
    registry: Arc<ApprovalRegistry>,
    id: Id,
    receiver: tokio::sync::mpsc::Receiver<Frame>,
}
impl ApprovalSubscription {
    pub(crate) async fn recv(&mut self) -> Option<Frame> {
        self.receiver.recv().await
    }
}
impl Drop for ApprovalSubscription {
    fn drop(&mut self) {
        // Poison recovery only performs denial and cleanup; it never authorizes.
        let mut state = match self.registry.inner.lock() {
            Ok(state) => state,
            Err(poison) => poison.into_inner(),
        };
        state.subscribers.remove(&self.id);
        if state.subscribers.is_empty() {
            for pending in state.pending.values_mut() {
                if let Some(sender) = pending.sender.take() {
                    let _delivery = sender.send(ToolApprovalOutcome::Disconnected);
                }
            }
        }
    }
}
pub(super) struct PendingGuard {
    registry: Arc<ApprovalRegistry>,
    id: Id,
}
impl Drop for PendingGuard {
    fn drop(&mut self) {
        match self.registry.inner.lock() {
            Ok(mut state) => {
                state.pending.remove(&self.id);
            }
            Err(poison) => {
                poison.into_inner().pending.remove(&self.id);
            }
        }
    }
}
impl ApprovalRegistry {
    pub(crate) fn subscribe(self: &Arc<Self>) -> Result<ApprovalSubscription, Error> {
        let id = Id::new_v4().map_err(|error| {
            master_err!(
                Entropy,
                "failed to generate approval subscription id",
                error
            )
        })?;
        let mut state = self.inner.lock().map_err(|error| {
            master_err!(
                Lifecycle,
                "approval registry lock is poisoned",
                std::io::Error::other(error.to_string())
            )
        })?;
        if state.subscribers.len() >= MAX_SUBSCRIBERS {
            return Err(master_err!(
                Resource,
                "approval subscriber capacity exceeded"
            ));
        }
        let (sender, receiver) = tokio::sync::mpsc::channel(protocol::MAX_PENDING_TOOL_APPROVALS);
        state.subscribers.insert(id, sender);
        Ok(ApprovalSubscription {
            registry: Arc::clone(self),
            id,
            receiver,
        })
    }
    pub(crate) fn list(&self, session_id: Id) -> Result<Vec<ToolApprovalRequest>, Error> {
        let state = self.inner.lock().map_err(|error| {
            master_err!(
                Lifecycle,
                "approval registry lock is poisoned",
                std::io::Error::other(error.to_string())
            )
        })?;
        let now = Instant::now();
        let mut pending: Vec<_> = state
            .pending
            .values()
            .filter(|entry| {
                entry.request.session_id == session_id
                    && entry.sender.is_some()
                    && entry.deadline > now
            })
            .map(|entry| {
                let mut request = entry.request.clone();
                request.timeout_ms = entry
                    .deadline
                    .saturating_duration_since(now)
                    .as_millis()
                    .max(1)
                    .min(u128::from(protocol::TOOL_APPROVAL_TIMEOUT_MS))
                    as u64;
                request
            })
            .collect();
        pending.sort_by_key(|request| request.approval_id);
        Ok(pending)
    }
    pub(crate) fn respond(
        &self,
        session_id: Id,
        approval_id: Id,
        tool_call_id: &str,
        decision: ToolApprovalResponse,
    ) -> Result<(), Error> {
        let mut state = self.inner.lock().map_err(|error| {
            master_err!(
                Lifecycle,
                "approval registry lock is poisoned",
                std::io::Error::other(error.to_string())
            )
        })?;
        let entry = state
            .pending
            .get_mut(&approval_id)
            .ok_or_else(|| master_err!(Protocol, "approval request is no longer active"))?;
        if entry.request.session_id != session_id
            || entry.request.tool_call_id != tool_call_id
            || entry.deadline <= Instant::now()
        {
            return Err(master_err!(
                Protocol,
                "approval response correlation is invalid"
            ));
        }
        let sender = entry
            .sender
            .take()
            .ok_or_else(|| master_err!(Protocol, "approval request was already resolved"))?;
        sender
            .send(match decision {
                ToolApprovalResponse::Approve => ToolApprovalOutcome::Approved,
                ToolApprovalResponse::Deny => ToolApprovalOutcome::Denied,
            })
            .map_err(|_outcome| master_err!(Protocol, "approval request is no longer active"))
    }
    pub(super) fn register(
        self: &Arc<Self>,
        request: ToolApprovalRequest,
        codec: &codec_json::JsonCodec,
        timeout: Duration,
    ) -> Result<
        Option<(
            PendingGuard,
            tokio::sync::oneshot::Receiver<ToolApprovalOutcome>,
        )>,
        Error,
    > {
        let frame = Frame::new(Message::ToolApprovalRequest(request.clone()));
        let encoded_bytes = crate::wire::encode_outbound_frame(codec, &frame)?.len();
        let mut state = self.inner.lock().map_err(|error| {
            master_err!(
                Lifecycle,
                "approval registry lock is poisoned",
                std::io::Error::other(error.to_string())
            )
        })?;
        if state.pending.len() >= protocol::MAX_PENDING_TOOL_APPROVALS
            || state
                .pending
                .values()
                .map(|entry| entry.encoded_bytes)
                .sum::<usize>()
                + encoded_bytes
                > MAX_PENDING_BYTES
        {
            return Err(master_err!(Resource, "pending approval capacity exceeded"));
        }
        state
            .subscribers
            .retain(|_, sender| sender.try_send(frame.clone()).is_ok());
        if state.subscribers.is_empty() {
            return Ok(None);
        }
        let (sender, receiver) = tokio::sync::oneshot::channel();
        state.pending.insert(
            request.approval_id,
            PendingApproval {
                deadline: Instant::now() + timeout,
                encoded_bytes,
                request: request.clone(),
                sender: Some(sender),
            },
        );
        Ok(Some((
            PendingGuard {
                registry: Arc::clone(self),
                id: request.approval_id,
            },
            receiver,
        )))
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
