//! What a turn holds while it works, and how a script says that it does not.
use crate::prelude::*;

use std::sync::Arc;

use base::BoxFuture;

/// A shared slot that a turn holds only while it works. Open and object-safe.
///
/// The engine gives every hold back while the turn is parked: when all its unfinished work
/// waits for someone else, such as a person who must answer.
pub trait Hold: Send + Sync {
    /// Gives the slot back at once; without effect when it is not held.
    fn give_back(&self);

    /// Takes the slot, waiting in line without a deadline; returns at once when it is held.
    ///
    /// Dropping the future leaves the line. The slot may then be held or not, and
    /// [`Self::give_back`] settles it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Internal`] when the slot can never be granted, as after a shutdown.
    fn take(&self) -> BoxFuture<'_, Result<(), Error>>;
}

/// How a script tells the engine whether it works itself. Open and object-safe.
///
/// A script counts as working from its start. One that never rests is never parked.
pub trait ScriptWork: Send + Sync {
    /// Adds the slot of the running script; the engine gives it back and takes it from now on.
    fn hold(&self, slot: Arc<dyn Hold>);

    /// The script only waits for its calls. Everything held may be given back now.
    fn rest(&self);

    /// The script goes on; resolves once everything is held again. Without effect while it works.
    ///
    /// Has no deadline and counts against no budget. Dropping it is safe when the script ends.
    ///
    /// # Errors
    ///
    /// As [`Hold::take`], or [`ErrorKind::Cancelled`] when the script was cut off while it
    /// waited. The script must end then.
    fn resume(&self) -> BoxFuture<'_, Result<(), Error>>;
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn Hold>();
    assert_send_sync::<dyn ScriptWork>();
};
