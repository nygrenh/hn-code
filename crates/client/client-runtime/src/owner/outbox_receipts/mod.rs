//! Outbox persistence receipts and active-row reconciliation.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module has its own focused imports"
)]
use crate::prelude::*;

use std::collections::BTreeMap;

use client_state::StoredIntent;
use client_state::view::{IntentId, OutboxPersistence, OutboxRow};
use id_base::{IdempotencyKey, MasterId};
use tokio::sync::mpsc;

use super::{OutboxPutResult, OutboxReceipt, OutboxReceiptTag, Owner};
use crate::events::{LocalStoreOperation, RuntimeEvent};
use crate::snapshot::OutboxWriteState;
use crate::worker::StoreJob;

impl Owner {
    pub(super) fn put_intent(&mut self, intent: IntentId, stored: StoredIntent) {
        let master = stored.master;
        let key = stored.idempotency_key;
        let Some(row) = self.active_outbox_row(intent, master, key) else {
            return;
        };
        if row.persistence == OutboxPersistence::MemoryOnly {
            return;
        }
        let Some(receipt) =
            self.ensure_receipt(intent, master, key, OutboxWriteState::AwaitingWrite)
        else {
            self.emit(RuntimeEvent::LocalStoreFailed {
                master: Some(master),
                operation: LocalStoreOperation::OutboxWrite,
                message: String::from("outbox receipt generation is exhausted"),
            });
            return;
        };
        let job = StoreJob::PutIntent {
            intent,
            generation: receipt.generation,
            stored,
        };
        let Some(store) = &self.store else {
            self.update_receipt_unless_durable(
                OutboxReceiptTag {
                    intent,
                    master,
                    key,
                    generation: receipt.generation,
                },
                OutboxWriteState::Unavailable,
            );
            self.emit(RuntimeEvent::LocalStoreFailed {
                master: Some(master),
                operation: LocalStoreOperation::OutboxWrite,
                message: String::from("outbox store is unavailable"),
            });
            return;
        };
        match store.try_send(job) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.fail_receipt(OutboxReceiptTag {
                    intent,
                    master,
                    key,
                    generation: receipt.generation,
                });
                self.emit(RuntimeEvent::LocalStoreFailed {
                    master: Some(master),
                    operation: LocalStoreOperation::QueueFull,
                    message: String::from("store queue is full"),
                });
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                self.fail_receipt(OutboxReceiptTag {
                    intent,
                    master,
                    key,
                    generation: receipt.generation,
                });
                self.emit(RuntimeEvent::LocalStoreFailed {
                    master: Some(master),
                    operation: LocalStoreOperation::OutboxWrite,
                    message: String::from("store worker is unavailable"),
                });
            }
        }
    }

    pub(super) fn mark_claimed(&mut self, intent: IntentId, master: MasterId, key: IdempotencyKey) {
        let _ignored = self.ensure_receipt(intent, master, key, OutboxWriteState::Durable);
    }

    pub(super) fn outbox_snapshot_data(
        &mut self,
    ) -> (
        BTreeMap<MasterId, Vec<OutboxRow>>,
        BTreeMap<IntentId, OutboxWriteState>,
    ) {
        let mut outboxes = BTreeMap::new();
        let mut active = BTreeMap::new();
        for master in self.state.masters() {
            let rows = self.state.outbox(master);
            for row in &rows {
                active.insert(row.intent, (master, row.idempotency_key));
            }
            outboxes.insert(master, rows);
        }
        self.outbox_receipts
            .retain(|intent, receipt| active.get(intent) == Some(&(receipt.master, receipt.key)));
        let mut states = BTreeMap::new();
        for (master, rows) in &outboxes {
            for row in rows {
                let state = match row.persistence {
                    OutboxPersistence::MemoryOnly => OutboxWriteState::MemoryOnly,
                    OutboxPersistence::Stored => self
                        .ensure_receipt(
                            row.intent,
                            *master,
                            row.idempotency_key,
                            OutboxWriteState::AwaitingWrite,
                        )
                        .map_or(OutboxWriteState::Unavailable, |receipt| receipt.state),
                };
                states.insert(row.intent, state);
            }
        }
        (outboxes, states)
    }

    pub(super) fn outbox_put(&mut self, tag: OutboxReceiptTag, result: OutboxPutResult) {
        if self
            .active_outbox_row(tag.intent, tag.master, tag.key)
            .is_none()
            || !self
                .outbox_receipts
                .get(&tag.intent)
                .is_some_and(|receipt| {
                    receipt.master == tag.master
                        && receipt.key == tag.key
                        && receipt.generation == tag.generation
                })
        {
            return;
        }
        let changed = match result {
            OutboxPutResult::Stored => self.update_receipt(
                tag.intent,
                tag.master,
                tag.key,
                tag.generation,
                OutboxWriteState::Durable,
            ),
            OutboxPutResult::Unavailable => {
                let changed =
                    self.update_receipt_unless_durable(tag, OutboxWriteState::Unavailable);
                self.emit(RuntimeEvent::LocalStoreFailed {
                    master: Some(tag.master),
                    operation: LocalStoreOperation::OutboxWrite,
                    message: String::from("outbox store is unavailable"),
                });
                changed
            }
            OutboxPutResult::Failed { operation, message } => {
                let changed = self.fail_receipt(tag);
                self.emit(RuntimeEvent::LocalStoreFailed {
                    master: Some(tag.master),
                    operation,
                    message,
                });
                changed
            }
        };
        if changed {
            self.publish();
        }
    }

    fn active_outbox_row(
        &self,
        intent: IntentId,
        master: MasterId,
        key: IdempotencyKey,
    ) -> Option<OutboxRow> {
        self.state
            .outbox(master)
            .into_iter()
            .find(|row| row.intent == intent && row.idempotency_key == key)
    }

    fn ensure_receipt(
        &mut self,
        intent: IntentId,
        master: MasterId,
        key: IdempotencyKey,
        initial: OutboxWriteState,
    ) -> Option<OutboxReceipt> {
        if let Some(receipt) = self.outbox_receipts.get_mut(&intent)
            && receipt.master == master
            && receipt.key == key
        {
            if initial == OutboxWriteState::Durable {
                receipt.state = OutboxWriteState::Durable;
            }
            return Some(*receipt);
        }
        let generation = self.store_generation.checked_add(1)?;
        self.store_generation = generation;
        let receipt = OutboxReceipt {
            master,
            key,
            generation,
            state: initial,
        };
        self.outbox_receipts.insert(intent, receipt);
        Some(receipt)
    }

    fn update_receipt(
        &mut self,
        intent: IntentId,
        master: MasterId,
        key: IdempotencyKey,
        generation: u64,
        state: OutboxWriteState,
    ) -> bool {
        if let Some(receipt) = self.outbox_receipts.get_mut(&intent)
            && receipt.master == master
            && receipt.key == key
            && receipt.generation == generation
        {
            if receipt.state == state {
                return false;
            }
            receipt.state = state;
            return true;
        }
        false
    }

    fn update_receipt_unless_durable(
        &mut self,
        tag: OutboxReceiptTag,
        state: OutboxWriteState,
    ) -> bool {
        if self
            .outbox_receipts
            .get(&tag.intent)
            .is_some_and(|receipt| receipt.state != OutboxWriteState::Durable)
        {
            self.update_receipt(tag.intent, tag.master, tag.key, tag.generation, state)
        } else {
            false
        }
    }

    fn fail_receipt(&mut self, tag: OutboxReceiptTag) -> bool {
        self.update_receipt_unless_durable(tag, OutboxWriteState::Failed)
    }
}
