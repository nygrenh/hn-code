//! Unpaired admission and per-device caps (S3-2 §8.1-§8.2): a separate unpaired cap,
//! token buckets per peer key and per source address, and live connections per device.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use id_base::DeviceId;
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
    devices: Arc<Mutex<HashMap<DeviceId, usize>>>,
    attempts: u32,
    per_token: Duration,
    max_per_device: usize,
}

/// Holds one of a device's connection slots until dropped.
#[derive(Debug)]
pub(crate) struct DeviceSlot {
    devices: Arc<Mutex<HashMap<DeviceId, usize>>>,
    device: DeviceId,
}

impl Drop for DeviceSlot {
    fn drop(&mut self) {
        let mut devices = self.devices.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = devices.get_mut(&self.device) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                devices.remove(&self.device);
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
            devices: Arc::new(Mutex::new(HashMap::new())),
            attempts,
            per_token: per_token.max(Duration::from_millis(1)),
            max_per_device,
        }
    }

    /// An unpaired slot, or `None` at the cap.
    pub(crate) fn unpaired(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.unpaired).try_acquire_owned().ok()
    }

    /// A connection slot of `device`, or `None` at its cap.
    pub(crate) fn device(&self, device: DeviceId) -> Option<DeviceSlot> {
        let mut devices = self.devices.lock().unwrap_or_else(PoisonError::into_inner);
        let count = devices.entry(device).or_insert(0);
        if *count >= self.max_per_device {
            return None;
        }
        *count = count.saturating_add(1);
        Some(DeviceSlot {
            devices: Arc::clone(&self.devices),
            device,
        })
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
