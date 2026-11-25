//! Runtime tests against in-test masters over loopback transport and Noise.
#![expect(
    clippy::panic,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "test fixtures assert their setup invariants by panicking"
)]

mod attention;
mod common;
mod connect;
mod contracts;
mod fake;
mod fake_profiles;
mod fake_work;
mod lifecycle;
mod pairing;
mod profiles;
mod queue;
mod stores;
