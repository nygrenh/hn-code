//! Captures of small flakes in temporary git repositories.
#![cfg(target_os = "linux")]
#![expect(
    clippy::unwrap_used,
    reason = "a failed fixture or assertion ends the test"
)]

mod fixture;

mod real;
mod refused;
