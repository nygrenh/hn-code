//! Small, hn-code-owned foundation types shared by the workspace.
//!
//! [`BoxFuture`] is the common return type for open asynchronous ports such as
//! [`hn_code_session::SessionRepository`]. It deliberately carries only the
//! `Send` and lifetime requirements that those ports need; runtime-specific
//! APIs remain in `hn-code-runtime-base`.
#![forbid(unsafe_code)]

use std::{future::Future, pin::Pin};

/// An owned error that can safely cross a task or thread boundary.
pub type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

/// A boxed, `Send` future whose lifetime is tied to the borrowed port.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A boxed, `Send` stream whose lifetime is tied to the borrowed port.
pub type BoxStream<'a, T> = Pin<Box<dyn futures_core::Stream<Item = T> + Send + 'a>>;

/// The intentionally small set of hn-code foundation types commonly imported by
/// implementation crates.
pub mod prelude;

/// Supported hn-code foundation types for explicit facade imports.
pub mod re_exports;
