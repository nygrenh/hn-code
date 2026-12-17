//! Coordinates a close request with the client owner and local state writer.
use crate::prelude::*;

use std::sync::Arc;
use std::time::{Duration, Instant};

use client_runtime::{ClientSnapshot, OutboxWriteCounts, re_exports::MasterId};
use iced::{Task, window};

pub(crate) use view::view;

use super::{App, Layer, Link, Message};
use crate::live::IntentSink;

const CLOSE_DEADLINE: Duration = Duration::from_secs(5);

mod drafts;
#[cfg(test)]
mod tests;
mod view;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    WaitingBarrier,
    WaitingReceipts,
    RiskConsent,
    UnknownConsent,
    Saving,
    ShuttingDown,
    SaveFailureConsent,
    ShutdownFailureConsent,
    WaitingProducers,
    WaitingPreferenceWrite,
    ProducerWaitConsent,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct CloseState {
    next_attempt: u64,
    active: Option<(window::Id, u64)>,
    deadline: Option<Instant>,
    pub(super) frozen: bool,
    pub(super) deferred_snapshot: Option<Arc<crate::model::Model>>,
    risk: Option<OutboxWriteCounts>,
    save_state: Option<crate::persist::UiState>,
    phase: Option<Phase>,
    prior_sink: Option<Arc<dyn IntentSink>>,
    dirty_layers: usize,
    next_consent: u64,
    consent: Option<u64>,
    deferred_pair_selection: Option<MasterId>,
    deferred_reconnect: Option<MasterId>,
    deferred_local_start: Option<Result<crate::connection::SecretText, Arc<Error>>>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Prompt {
    pub(crate) window: window::Id,
    pub(crate) attempt: u64,
    pub(crate) consent: u64,
    pub(crate) counts: Option<OutboxWriteCounts>,
    pub(crate) failed: bool,
    pub(crate) dirty_layers: usize,
    pub(crate) producer_wait: bool,
}

impl App {
    pub(crate) fn close_requested(&mut self, id: window::Id) -> Task<Message> {
        if self.close.active.is_some() {
            return Task::none();
        }
        self.begin_close(id)
    }

    fn begin_close(&mut self, window: window::Id) -> Task<Message> {
        self.close.next_attempt = self.close.next_attempt.saturating_add(1);
        let attempt = self.close.next_attempt;
        let deadline = Instant::now() + CLOSE_DEADLINE;
        self.close.active = Some((window, attempt));
        self.close.deadline = Some(deadline);
        self.close.frozen = true;
        // The release may arrive while frozen and be dropped.
        self.workbench.release_divider();
        self.close.phase = Some(Phase::WaitingBarrier);
        self.close.prior_sink = self.sink.clone();
        self.close.dirty_layers = drafts::count(self);
        self.sink = None;
        if self.connection.starting_local || self.connection_producers_pending() {
            self.close.phase = Some(Phase::WaitingProducers);
            return Task::perform(
                async move {
                    tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
                },
                move |_| Message::CloseProducerTimeout { window, attempt },
            );
        }
        self.start_close_probe(window, attempt, deadline)
    }

    fn start_close_probe(
        &mut self,
        window: window::Id,
        attempt: u64,
        deadline: Instant,
    ) -> Task<Message> {
        let Link::Live(live) = &self.link else {
            let snapshot = self.close_last_snapshot();
            let counts = snapshot.outbox_write_counts();
            match self.checkpoint_snapshot(&snapshot) {
                Ok(state) => self.close.save_state = Some(state),
                Err(error) => {
                    self.local_notice(super::LocalOperation::CloseCheck, error, None);
                    self.close.phase = Some(Phase::UnknownConsent);
                    return self.show_close_prompt(window, attempt, Some(counts), true);
                }
            }
            if matches!(self.link, Link::Down(super::LinkDown::Stopped)) {
                self.close.phase = Some(Phase::UnknownConsent);
                return self.show_close_prompt(window, attempt, Some(counts), true);
            }
            return self.show_prompt_or_save(window, attempt, counts);
        };
        let handle = live.handle().clone();
        Task::perform(
            async move {
                handle
                    .snapshot_after_commands(deadline)
                    .await
                    .map_err(|error| {
                        Arc::new(error_base::translate(
                            error,
                            ErrorKind::Runtime,
                            "close snapshot could not be read",
                        ))
                    })
            },
            move |result| Message::CloseBarrier {
                window,
                attempt,
                deadline,
                receipts_checked: false,
                result,
            },
        )
    }

    fn close_last_snapshot(&self) -> Arc<ClientSnapshot> {
        Arc::clone(
            self.close
                .deferred_snapshot
                .as_ref()
                .map_or(&self.model.snapshot, |model| &model.snapshot),
        )
    }

    pub(super) fn set_live_sink(&mut self, sink: Arc<dyn IntentSink>) {
        if self.close.frozen {
            self.close.prior_sink = Some(sink);
        } else {
            self.sink = Some(sink);
        }
    }

    fn connection_producers_pending(&self) -> bool {
        matches!(self.link, Link::Starting)
            || self.connection.local.busy.is_some()
            || self.connection.pairing.is_some()
            || self.connection.pair_request.is_some()
            || self.connection.revoke_self.is_some()
            || self.connection.removing.is_some()
            || self
                .connection
                .auto_connect
                .values()
                .any(|toggle| toggle.saving)
    }

    const fn waiting_for_connection_producers(&self) -> bool {
        matches!(self.close.phase, Some(Phase::WaitingProducers))
    }

    pub(crate) const fn close_in_progress(&self) -> bool {
        self.close.active.is_some()
    }

    pub(crate) const fn close_shutdown_failed(&self) -> bool {
        matches!(self.close.phase, Some(Phase::ShutdownFailureConsent))
    }

    pub(crate) const fn close_save_failed(&self) -> bool {
        matches!(self.close.phase, Some(Phase::SaveFailureConsent))
    }

    pub(crate) fn connection_producers_settled(&mut self) -> Task<Message> {
        let Some((window, attempt)) = self.close.active else {
            return Task::none();
        };
        if !self.waiting_for_connection_producers()
            || self.connection.starting_local
            || self.connection_producers_pending()
        {
            return Task::none();
        }
        self.close.phase = Some(Phase::WaitingBarrier);
        let deadline = self.close.deadline.unwrap_or_else(Instant::now);
        self.start_close_probe(window, attempt, deadline)
    }

    pub(crate) fn connect_after_local_operation(&mut self, master: MasterId) -> Task<Message> {
        if self.close.frozen {
            self.close.deferred_reconnect = Some(master);
            Task::none()
        } else {
            // A version mismatch is terminal until the user disconnects.
            if self.connection.entry(master).is_some_and(|entry| {
                matches!(
                    entry.phase,
                    client_state::view::MasterPhase::VersionMismatch { .. }
                )
            }) {
                drop(self.connection_update(crate::connection::ConnMsg::Disconnect(master)));
            }
            self.connection_update(crate::connection::ConnMsg::Connect(master))
        }
    }

    pub(crate) fn defer_pair_selection(&mut self, master: MasterId) -> bool {
        if self.close.frozen {
            self.close.deferred_pair_selection = Some(master);
        }
        self.close.frozen
    }

    pub(crate) fn defer_local_start(
        &mut self,
        result: Result<crate::connection::SecretText, Arc<Error>>,
    ) {
        self.close.deferred_local_start = Some(result);
    }

    pub(crate) fn close_producer_timeout(
        &mut self,
        window: window::Id,
        attempt: u64,
    ) -> Task<Message> {
        if self.close.active != Some((window, attempt)) || !self.waiting_for_connection_producers()
        {
            return Task::none();
        }
        self.close.phase = Some(Phase::ProducerWaitConsent);
        self.show_close_prompt(window, attempt, None, false)
    }

    pub(crate) fn close_barrier(
        &mut self,
        window: window::Id,
        attempt: u64,
        deadline: Instant,
        receipts_checked: bool,
        result: Result<Arc<ClientSnapshot>, Arc<Error>>,
    ) -> Task<Message> {
        let phase = if receipts_checked {
            Phase::WaitingReceipts
        } else {
            Phase::WaitingBarrier
        };
        if self.close.active != Some((window, attempt)) || self.close.phase != Some(phase) {
            return Task::none();
        }
        match result {
            Ok(snapshot) => {
                let counts = snapshot.outbox_write_counts();
                if !receipts_checked
                    && counts.awaiting_write > 0
                    && let Link::Live(live) = &self.link
                {
                    self.close.phase = Some(Phase::WaitingReceipts);
                    let mut handle = live.handle().clone();
                    return Task::perform(
                        async move {
                            let mut latest = handle.snapshot();
                            while latest.outbox_write_counts().awaiting_write > 0 {
                                let until = tokio::time::Instant::from_std(deadline);
                                match tokio::time::timeout_at(until, handle.changed()).await {
                                    Ok(Ok(snapshot)) => latest = snapshot,
                                    _ => break,
                                }
                            }
                            latest
                        },
                        move |snapshot| Message::CloseBarrier {
                            window,
                            attempt,
                            deadline,
                            receipts_checked: true,
                            result: Ok(snapshot),
                        },
                    );
                }
                match self.checkpoint_snapshot(&snapshot) {
                    Ok(state) => self.close.save_state = Some(state),
                    Err(error) => {
                        self.local_notice(super::LocalOperation::CloseCheck, error, None);
                        self.close.phase = Some(Phase::UnknownConsent);
                        return self.show_close_prompt(window, attempt, None, true);
                    }
                }
                self.show_prompt_or_save(window, attempt, counts)
            }
            Err(error) => {
                self.local_notice(super::LocalOperation::CloseCheck, error, None);
                let fallback = self.close_last_snapshot();
                let counts = fallback.outbox_write_counts();
                match self.checkpoint_snapshot(&fallback) {
                    Ok(state) => self.close.save_state = Some(state),
                    Err(checkpoint_error) => {
                        self.local_notice(
                            super::LocalOperation::CloseCheck,
                            checkpoint_error,
                            None,
                        );
                    }
                }
                self.close.phase = Some(Phase::UnknownConsent);
                self.show_close_prompt(window, attempt, Some(counts), true)
            }
        }
    }

    pub(crate) fn close_consent(
        &mut self,
        window: window::Id,
        attempt: u64,
        consent: u64,
        proceed: bool,
    ) -> Task<Message> {
        if self.close.active != Some((window, attempt)) {
            return Task::none();
        }
        if proceed && self.close.phase == Some(Phase::ProducerWaitConsent) {
            return Task::none();
        }
        let is_prompt = self.layers.close_consent().is_some_and(|prompt| {
            prompt.window == window && prompt.attempt == attempt && prompt.consent == consent
        });
        if !is_prompt
            || self.close.consent != Some(consent)
            || !matches!(
                self.close.phase,
                Some(
                    Phase::RiskConsent
                        | Phase::UnknownConsent
                        | Phase::SaveFailureConsent
                        | Phase::ShutdownFailureConsent
                        | Phase::ProducerWaitConsent
                )
            )
        {
            return Task::none();
        }
        self.layers.set_close_consent(None);
        if proceed {
            if self.close.phase == Some(Phase::SaveFailureConsent) {
                return self.finish_close(window, attempt);
            }
            if self.close.phase == Some(Phase::ShutdownFailureConsent) {
                return self.close_window(window, attempt);
            }
            self.save_and_close(window, attempt)
        } else {
            let shutdown_failed = self.close.phase == Some(Phase::ShutdownFailureConsent);
            self.close.active = None;
            self.close.deadline = None;
            self.close.frozen = false;
            self.close.risk = None;
            self.close.save_state = None;
            self.close.phase = None;
            self.close.consent = None;
            if shutdown_failed {
                self.close.prior_sink = None;
                self.sink = None;
                self.link = Link::Down(super::LinkDown::Stopped);
            } else {
                let prior_sink = self.close.prior_sink.take();
                if matches!(self.link, Link::Live(_) | Link::Demo) {
                    self.sink = prior_sink;
                }
            }
            let local = if let Some(result) = self.close.deferred_local_start.take() {
                self.connection.starting_local = true;
                self.local_master_started(result)
            } else {
                Task::none()
            };
            let snapshot = if let Some(model) = self.close.deferred_snapshot.take() {
                self.update(Message::Snapshot(model))
            } else {
                self.open_active();
                Task::none()
            };
            let selection = self
                .close
                .deferred_pair_selection
                .take()
                .map_or_else(Task::none, |master| {
                    self.connection_update(crate::connection::ConnMsg::Select(master))
                });
            let reconnect = self
                .close
                .deferred_reconnect
                .take()
                .map_or_else(Task::none, |master| {
                    self.connect_after_local_operation(master)
                });
            Task::batch([
                local,
                snapshot,
                selection,
                reconnect,
                self.resume_preferences_save(),
            ])
        }
    }

    fn show_prompt_or_save(
        &mut self,
        window: window::Id,
        attempt: u64,
        counts: OutboxWriteCounts,
    ) -> Task<Message> {
        if counts.unsafe_rows() > 0 || self.close.dirty_layers > 0 {
            self.close.phase = Some(Phase::RiskConsent);
            self.show_close_prompt(window, attempt, Some(counts), false)
        } else {
            self.save_and_close(window, attempt)
        }
    }

    fn show_close_prompt(
        &mut self,
        window: window::Id,
        attempt: u64,
        counts: Option<OutboxWriteCounts>,
        failed: bool,
    ) -> Task<Message> {
        self.close.risk = counts;
        let failed = failed && self.close.phase == Some(Phase::UnknownConsent);
        self.close.next_consent = self.close.next_consent.saturating_add(1);
        let consent = self.close.next_consent;
        self.close.consent = Some(consent);
        self.layers.set_close_consent(Some(Prompt {
            window,
            attempt,
            consent,
            counts,
            failed,
            dirty_layers: self.close.dirty_layers,
            producer_wait: self.close.phase == Some(Phase::ProducerWaitConsent),
        }));
        Task::none()
    }

    fn save_and_close(&mut self, window: window::Id, attempt: u64) -> Task<Message> {
        let Some(path) = self.state_path.clone() else {
            return self.finish_close(window, attempt);
        };
        if self.writer.writing {
            self.close.phase = Some(Phase::WaitingPreferenceWrite);
            return Task::none();
        }
        self.close.phase = Some(Phase::Saving);
        let state = self
            .close
            .save_state
            .clone()
            .unwrap_or_else(|| self.capture_ui_state());
        Task::perform(super::save::write_ui_state(path, state), move |result| {
            Message::CloseSaved {
                window,
                attempt,
                result,
            }
        })
    }

    pub(super) fn resume_close_save(&mut self) -> Task<Message> {
        if let Some((window, attempt)) = self.close.active
            && self.close.phase == Some(Phase::WaitingPreferenceWrite)
        {
            return self.save_and_close(window, attempt);
        }
        Task::none()
    }

    pub(crate) fn close_saved(
        &mut self,
        window: window::Id,
        attempt: u64,
        result: Result<(), Arc<Error>>,
    ) -> Task<Message> {
        if self.close.active != Some((window, attempt)) || self.close.phase != Some(Phase::Saving) {
            return Task::none();
        }
        match result {
            Ok(()) => {
                if let Some(state) = self.close.save_state.clone() {
                    self.accept_checkpoint(&state);
                }
                self.finish_close(window, attempt)
            }
            Err(error) => {
                self.local_notice(super::LocalOperation::SaveUi, error, None);
                self.close.phase = Some(Phase::SaveFailureConsent);
                self.show_close_prompt(window, attempt, self.close.risk, true)
            }
        }
    }

    fn finish_close(&mut self, window: window::Id, attempt: u64) -> Task<Message> {
        if self.close.active != Some((window, attempt)) {
            return Task::none();
        }
        self.sink = None;
        self.close.phase = Some(Phase::ShuttingDown);
        match std::mem::replace(&mut self.link, Link::Down(super::LinkDown::Closing)) {
            Link::Live(live) => Task::perform(live.shutdown(), move |result| {
                Message::CloseShutdownFinished {
                    window,
                    attempt,
                    result: result.map_err(Arc::new),
                }
            }),
            _ => self.close_window(window, attempt),
        }
    }

    pub(crate) fn close_shutdown_finished(
        &mut self,
        window: window::Id,
        attempt: u64,
        result: Result<(), Arc<Error>>,
    ) -> Task<Message> {
        if self.close.active != Some((window, attempt))
            || self.close.phase != Some(Phase::ShuttingDown)
        {
            return Task::none();
        }
        match result {
            Ok(()) => self.close_window(window, attempt),
            Err(error) => {
                self.local_notice(super::LocalOperation::Shutdown, error, None);
                self.close.phase = Some(Phase::ShutdownFailureConsent);
                self.show_close_prompt(window, attempt, self.close.risk, true)
            }
        }
    }

    fn close_window(&mut self, window: window::Id, attempt: u64) -> Task<Message> {
        if self.close.active != Some((window, attempt)) {
            return Task::none();
        }
        self.close.active = None;
        self.close.consent = None;
        self.close.deadline = None;
        self.close.risk = None;
        self.close.save_state = None;
        self.close.phase = None;
        self.close.prior_sink = None;
        self.layers.set_close_consent(None);
        self.perf.unwatch();
        Task::batch([window::close(window), iced::exit()])
    }
}
