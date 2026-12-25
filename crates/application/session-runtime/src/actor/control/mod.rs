//! The control inbox: Stop, rename, queue edits, the archive gate and subscription
//! registration, never behind work.
use crate::prelude::*;

use std::sync::Arc;

use session::{
    StopOrigin,
    re_exports::{EventSeq, ItemId},
};
use work_queue::{Attribution, CommandKind, StateKind, StopScope, WorkCommand};

use crate::{
    DeltaMode, SetTitleRequest, StopAccepted, StopRequest, StopTargetState, SubscribeRequest,
    Subscription, TitleAccepted, handle::Control, ids, subscription::Attach,
};

use super::{
    SessionActor, now,
    run::respond,
    work::{Seen, idempotency_record},
};

impl SessionActor {
    pub(super) async fn on_control(&mut self, control: Control) -> Result<(), Error> {
        match control {
            Control::Stop(request, reply) => {
                let result = self.stop(request).await;
                respond(reply, result)
            }
            Control::SetTitle(request, reply) => {
                let result = self.set_title(request).await;
                respond(reply, result)
            }
            Control::Subscribe(request, reply) => {
                let result = self.register(request).await;
                respond(reply, result)
            }
            Control::RespondApproval(request, reply) => {
                let result = self.respond_approval(*request).await;
                respond(reply, result)
            }
            Control::RespondPlan(request, reply) => {
                let result = self.respond_plan(*request).await;
                respond(reply, result)
            }
            Control::RespondSummaryChoice(request, reply) => {
                let result = self.respond_summary_choice(request).await;
                respond(reply, result)
            }
            Control::ReadSummaryChoice(choice, reply) => respond(reply, self.open_question(choice)),
            Control::ReadApproval(approval, reply) => {
                let result = self.approval_row(approval).await;
                respond(reply, result)
            }
            Control::ContextUsage(reply) => {
                let result = self.usage_target();
                respond(reply, result.map(|target| (self.usage.meter(), target)))
            }
            Control::ProfilesChanged => {
                self.readmit_turn_lane();
                self.measure_usage()
            }
            Control::OpenScript(reply) => respond(reply, Ok(self.open_script())),
            Control::Edit(request, reply) => {
                let result = self.edit(*request).await;
                respond(reply, result)
            }
            Control::SubscribeQueue(request, reply) => {
                let result = self.register_queue(request);
                respond(reply, result)
            }
            Control::ListQueue(include_terminal, reply) => {
                let result = self.list_queue(include_terminal).await;
                respond(reply, result)
            }
            Control::ReadItem(item, reply) => {
                let result = self.item_now(item).await;
                respond(reply, result)
            }
            Control::ReadHistory(item, limit, reply) => {
                let result = self
                    .read(
                        self.db.item_history(item, limit),
                        "item history read failed",
                    )
                    .await;
                respond(reply, result)
            }
            Control::CollectBlobs(request, reply) => {
                let result = self.collect_blobs(request).await;
                respond(reply, result)
            }
            Control::Archive(reply) => {
                let result = self.archive();
                respond(reply, result)
            }
            Control::Unarchive(reply) => {
                self.unarchive();
                respond(reply, Ok(()))
            }
            // The loop handles shutdown before dispatching here.
            Control::Shutdown(waiter) => {
                let _gone = waiter.send(());
                Ok(())
            }
        }
    }

    /// One transaction: the Stop record, cancels, stop requests, cancelled approvals.
    async fn stop(&mut self, request: StopRequest) -> Result<StopAccepted, Error> {
        let StopRequest { scope, by, key } = request;
        let digest = WorkCommand::Stop(scope).digest();
        let reference = match self.check_key(by, key, digest).await? {
            Seen::Replay(item) => return self.replayed_stop(item).await,
            Seen::New(reference) => reference,
        };
        let at = now()?;
        let stop_item = ids::item_id()?;
        let attribution = Attribution { by, at };
        let record = idempotency_record(reference, CommandKind::Stop, digest, Some(stop_item), at)?;
        let planned = match self.session.stop(
            stop_item,
            scope,
            attribution,
            Some(record.clone()),
            &mut self.ids,
        ) {
            Ok(planned) => planned,
            Err(error) => match (scope, error.kind()) {
                (
                    StopScope::Item(target),
                    session::ErrorKind::Queue {
                        kind: work_queue::ErrorKind::ItemNotFound { .. },
                    },
                ) => {
                    let target = self.item_now(target).await?;
                    self.session
                        .stop_terminal(stop_item, &target, attribution, Some(record), &mut self.ids)
                        .map_err(|source| Error::session(source, "stop planning failed"))?
                }
                _ => return Err(Error::session(error, "stop planning failed")),
            },
        };
        let targets: Vec<StopTargetState> = planned
            .commit()
            .stop_targets()
            .iter()
            .map(|target| StopTargetState {
                item: target.target_item,
                state: target.result,
            })
            .collect();
        self.commit(planned).await?;
        let origin = StopOrigin { stop_item, by };
        for target in &targets {
            match target.state {
                StateKind::Stopping
                    if self
                        .turn
                        .as_ref()
                        .is_some_and(|child| child.item == target.item) =>
                {
                    self.begin_drain(origin);
                }
                StateKind::Stopping
                    if self
                        .summary
                        .as_ref()
                        .is_some_and(|child| child.item == target.item) =>
                {
                    self.stop_summary(origin);
                }
                StateKind::Stopping
                    if self.job.as_ref().is_some_and(|job| job.item == target.item) =>
                {
                    self.begin_job_drain(origin);
                }
                StateKind::Stopping
                    if self
                        .background
                        .as_ref()
                        .is_some_and(|job| job.item == target.item) =>
                {
                    self.stop_background(origin);
                }
                StateKind::Cancelled => self.cancel_admission(target.item),
                _ => {}
            }
        }
        Ok(StopAccepted {
            stop_item,
            targets,
            replayed: false,
        })
    }

    async fn replayed_stop(&self, stop_item: Option<ItemId>) -> Result<StopAccepted, Error> {
        let stop_item = stop_item
            .ok_or_else(|| session_runtime_err!(Internal, "a stop record names its item"))?;
        let stored = self
            .read(self.db.stop_targets(stop_item), "stop targets read failed")
            .await?;
        let mut targets = Vec::with_capacity(stored.len());
        for target in stored {
            let state = self.item_now(target.item_id).await?.state().kind();
            targets.push(StopTargetState {
                item: target.item_id,
                state,
            });
        }
        Ok(StopAccepted {
            stop_item,
            targets,
            replayed: true,
        })
    }

    async fn set_title(&mut self, request: SetTitleRequest) -> Result<TitleAccepted, Error> {
        self.ensure_open()?;
        let SetTitleRequest { title, by, key } = request;
        let digest = WorkCommand::SetTitle(title.clone()).digest();
        let reference = match self.check_key(by, key, digest).await? {
            Seen::Replay(item) => {
                let item = item.ok_or_else(|| {
                    session_runtime_err!(Internal, "a rename record names its item")
                })?;
                return Ok(TitleAccepted {
                    item,
                    replayed: true,
                });
            }
            Seen::New(reference) => reference,
        };
        let at = now()?;
        let item = ids::item_id()?;
        let record = idempotency_record(reference, CommandKind::SetTitle, digest, Some(item), at)?;
        let planned = self
            .session
            .set_title(
                item,
                title,
                Attribution { by, at },
                Some(record),
                &mut self.ids,
            )
            .map_err(|source| Error::session(source, "rename planning failed"))?;
        self.commit(planned).await?;
        Ok(TitleAccepted {
            item,
            replayed: false,
        })
    }

    /// Checks the cursor and attaches the live sinks in this one step (S3-2 §5.2).
    async fn register(&mut self, request: SubscribeRequest) -> Result<Subscription, Error> {
        let head = self
            .session
            .head()
            .copied()
            .ok_or_else(|| session_runtime_err!(Internal, "an open session has a head"))?;
        let cursor = request.from;
        if cursor.after_seq > head.seq().get() {
            return Err(mismatch());
        }
        if let Some(expected) = cursor.after_hash {
            let seq = EventSeq::new(cursor.after_seq).map_err(|_zero| mismatch())?;
            let page = self
                .read(self.db.read_events(seq, 1), "cursor read failed")
                .await?;
            let stored = page
                .records
                .first()
                .filter(|record| record.record().seq() == seq)
                .map(session::re_exports::EncodedRecord::hash);
            if stored != Some(expected) {
                return Err(mismatch());
            }
        }
        let live = match request.deltas {
            DeltaMode::Off => None,
            DeltaMode::On => {
                let (snapshot, receiver) = self.live.subscribe();
                Some((Arc::clone(&self.live), snapshot, receiver))
            }
        };
        let usage = self.usage.watch();
        self.measure_usage()?;
        let parts = self.config.parts();
        Ok(Subscription::new(Attach {
            db: Arc::clone(&self.db),
            store_deadline: parts.store_op_deadline,
            page_bytes: parts.replay_page_bytes,
            head_seq: head.seq().get(),
            head_hash: Some(head.hash()),
            after_seq: cursor.after_seq,
            notices: self.publisher.notices(),
            status: self.publisher.status(),
            usage,
            live,
        }))
    }
}

fn mismatch() -> Error {
    session_runtime_err!(
        CursorMismatch,
        "subscription cursor does not match this session"
    )
}
