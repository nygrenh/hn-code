//! Hierarchical cancellation.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use std::{fmt, future::Future};

/// A cancellation signal shared by an owner and its children.
///
/// Cancelling a token cancels every token derived from it with
/// [`Self::child`]; cancelling a child never affects its parent. Cancellation
/// is permanent. Clones share one signal.
///
/// This wraps `tokio_util::sync::CancellationToken`, which stays a private
/// implementation detail.
#[derive(Clone, Default)]
pub struct CancellationToken(tokio_util::sync::CancellationToken);

impl CancellationToken {
    /// Creates an uncancelled root token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a token that is cancelled when `self` is cancelled.
    ///
    /// A child of an already cancelled token starts cancelled.
    pub fn child(&self) -> Self {
        Self(self.0.child_token())
    }

    /// Cancels this token and all its descendants. Idempotent.
    pub fn cancel(&self) {
        self.0.cancel();
    }

    /// Returns whether this token or an ancestor has been cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }

    /// Waits until this token is cancelled.
    ///
    /// Resolves immediately when already cancelled. There is no deadline: the
    /// caller selects against its own deadline. Dropping the future is the
    /// only cancellation point and has no side effect.
    pub fn cancelled(&self) -> impl Future<Output = ()> + Send + '_ {
        self.0.cancelled()
    }

    /// Like [`Self::cancelled`], but owns a clone so the future is `'static`.
    pub fn cancelled_owned(self) -> impl Future<Output = ()> + Send + 'static {
        self.0.cancelled_owned()
    }
}

impl fmt::Debug for CancellationToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CancellationToken")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<CancellationToken>();
};
