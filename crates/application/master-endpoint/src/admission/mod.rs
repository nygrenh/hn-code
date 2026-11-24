//! Unpaired admission and per-device caps (S3-2 §8.1-§8.2): a separate unpaired cap,
//! token buckets per peer key and per source address, and the live connections of each
//! device, which a revocation closes (S3-1 §7.4).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use id_base::DeviceId;
use runtime_base::CancellationToken;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Buckets kept before full ones are pruned.
const MAX_BUCKETS: usize = 4_096;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum BucketKey {
    Key([u8; 32]),
    Address(IpAddr),
}

#[derive(Clone, Copy, Debug)]
struct Bucket {
    tokens: u32,
    refilled_at: Instant,
}

/// Shared admission state of one endpoint.
#[derive(Debug)]
pub(crate) struct Admission {
    unpaired: Arc<Semaphore>,
    buckets: Mutex<HashMap<BucketKey, Bucket>>,
    live: Arc<Mutex<Live>>,
    attempts: u32,
    per_token: Duration,
    max_per_device: usize,
}

/// Live connections by device, each with the token that closes it on revocation.
#[derive(Debug, Default)]
struct Live {
    next: u64,
    devices: HashMap<DeviceId, Vec<(u64, CancellationToken)>>,
    /// Devices revoked while this endpoint ran; their slots are refused from then on.
    revoked: HashSet<DeviceId>,
}

fn live(live: &Mutex<Live>) -> MutexGuard<'_, Live> {
    live.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The live device connections of a running [`Endpoint`](crate::Endpoint), for the admin
/// channel to close a device's connections after a local revocation.
#[derive(Clone)]
pub struct DeviceConnections(pub(crate) Arc<Admission>);

impl std::fmt::Debug for DeviceConnections {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeviceConnections")
            .finish_non_exhaustive()
    }
}

impl DeviceConnections {
    /// Refuses `device` from now on and closes its live connections. Returns how many.
    pub(crate) fn revoke(&self, device: DeviceId) -> usize {
        self.0.revoke(device, None)
    }
}

/// Why a device slot was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SlotRefused {
    /// The device holds its maximum of live connections.
    Full,
    /// The device was revoked.
    Revoked,
}

/// Holds one of a device's connection slots until dropped.
#[derive(Debug)]
pub(crate) struct DeviceSlot {
    live: Arc<Mutex<Live>>,
    device: DeviceId,
    id: u64,
}

impl DeviceSlot {
    /// The slot's id, to exempt its own connection from a revocation.
    pub(crate) const fn id(&self) -> u64 {
        self.id
    }
}

impl Drop for DeviceSlot {
    fn drop(&mut self) {
        let mut live = live(&self.live);
        if let Some(slots) = live.devices.get_mut(&self.device) {
            slots.retain(|(id, _)| *id != self.id);
            if slots.is_empty() {
                live.devices.remove(&self.device);
            }
        }
    }
}

impl Admission {
    pub(crate) fn new(
        max_unpaired: usize,
        attempts: u32,
        window: Duration,
        max_per_device: usize,
    ) -> Self {
        let per_token = window.checked_div(attempts.max(1)).unwrap_or(window);
        Self {
            unpaired: Arc::new(Semaphore::new(max_unpaired)),
            buckets: Mutex::new(HashMap::new()),
            live: Arc::new(Mutex::new(Live::default())),
            attempts,
            per_token: per_token.max(Duration::from_millis(1)),
            max_per_device,
        }
    }

    /// An unpaired slot, or `None` at the cap.
    pub(crate) fn unpaired(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.unpaired).try_acquire_owned().ok()
    }

    /// A connection slot of `device`; `revoke` is cancelled when the device is revoked.
    pub(crate) fn device(
        &self,
        device: DeviceId,
        revoke: CancellationToken,
    ) -> Result<DeviceSlot, SlotRefused> {
        let mut live = live(&self.live);
        if live.revoked.contains(&device) {
            return Err(SlotRefused::Revoked);
        }
        let id = live.next;
        live.next = live.next.wrapping_add(1);
        let slots = live.devices.entry(device).or_default();
        if slots.len() >= self.max_per_device {
            return Err(SlotRefused::Full);
        }
        slots.push((id, revoke));
        Ok(DeviceSlot {
            live: Arc::clone(&self.live),
            device,
            id,
        })
    }

    /// Refuses `device` from now on and cancels its live connections except `keep`, the
    /// caller's own, which closes after its reply. Returns how many were cancelled.
    pub(crate) fn revoke(&self, device: DeviceId, keep: Option<u64>) -> usize {
        let mut live = live(&self.live);
        live.revoked.insert(device);
        let Some(slots) = live.devices.get(&device) else {
            return 0;
        };
        let mut cancelled = 0;
        for (id, token) in slots {
            if Some(*id) != keep {
                token.cancel();
                cancelled += 1;
            }
        }
        cancelled
    }

    /// The wait before `address` may try again, if its bucket is empty. Takes nothing.
    pub(crate) fn address_throttled(
        &self,
        address: Option<IpAddr>,
        now: Instant,
    ) -> Option<Duration> {
        let address = address?;
        let mut buckets = self.buckets.lock().unwrap_or_else(PoisonError::into_inner);
        let bucket = self.refill(&mut buckets, BucketKey::Address(address), now);
        (bucket.tokens == 0).then(|| self.retry_after(bucket, now))
    }

    /// Takes one pairing attempt from the key's and the address's buckets, or reports the
    /// wait when either is empty (then nothing is taken).
    pub(crate) fn pairing_attempt(
        &self,
        key: [u8; 32],
        address: Option<IpAddr>,
        now: Instant,
    ) -> Result<(), Duration> {
        let mut buckets = self.buckets.lock().unwrap_or_else(PoisonError::into_inner);
        if buckets.len() > MAX_BUCKETS {
            self.prune(&mut buckets, now);
        }
        let mut keys = vec![BucketKey::Key(key)];
        keys.extend(address.map(BucketKey::Address));
        let mut wait = None;
        for bucket_key in &keys {
            let bucket = self.refill(&mut buckets, *bucket_key, now);
            if bucket.tokens == 0 {
                wait = Some(self.retry_after(bucket, now));
            }
        }
        if let Some(wait) = wait {
            return Err(wait);
        }
        for bucket_key in &keys {
            if let Some(bucket) = buckets.get_mut(bucket_key) {
                bucket.tokens = bucket.tokens.saturating_sub(1);
            }
        }
        Ok(())
    }

    fn refill(
        &self,
        buckets: &mut HashMap<BucketKey, Bucket>,
        key: BucketKey,
        now: Instant,
    ) -> Bucket {
        let full = Bucket {
            tokens: self.attempts,
            refilled_at: now,
        };
        let bucket = buckets.entry(key).or_insert(full);
        let elapsed = now.saturating_duration_since(bucket.refilled_at);
        let per_token = self.per_token.as_nanos().max(1);
        let gained = elapsed.as_nanos() / per_token;
        if gained > 0 {
            let gained_tokens = u32::try_from(gained).unwrap_or(u32::MAX);
            bucket.tokens = bucket
                .tokens
                .saturating_add(gained_tokens)
                .min(self.attempts);
            let advance = self.per_token.saturating_mul(gained_tokens);
            bucket.refilled_at = bucket
                .refilled_at
                .checked_add(advance)
                .unwrap_or(now)
                .min(now);
        }
        *bucket
    }

    fn retry_after(&self, bucket: Bucket, now: Instant) -> Duration {
        let elapsed = now.saturating_duration_since(bucket.refilled_at);
        self.per_token
            .saturating_sub(elapsed)
            .max(Duration::from_millis(1))
    }

    fn prune(&self, buckets: &mut HashMap<BucketKey, Bucket>, now: Instant) {
        let keys: Vec<BucketKey> = buckets.keys().copied().collect();
        for key in keys {
            if self.refill(buckets, key, now).tokens >= self.attempts {
                buckets.remove(&key);
            }
        }
    }
}
