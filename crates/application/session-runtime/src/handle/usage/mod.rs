//! Context usage: one value now, and the nudge after a profile change.
use crate::prelude::*;

use tokio::sync::oneshot;

use super::{Control, SessionHandle, receive, send};
use crate::{ContextUsageView, Inbox};

impl SessionHandle {
    /// Measures how full the model's window is with the next request. `None` means the
    /// session has no usable profile.
    ///
    /// The actor only names what to measure; the measurement runs in this future, after any
    /// other one of the session.
    ///
    /// # Errors
    ///
    /// `Busy`, `Unavailable`, and as [`ContextMeter::measure_stored`]. No side effects.
    ///
    /// # Cancellation
    ///
    /// Dropping the future changes nothing. Each read has its own deadline; the caller
    /// bounds the whole.
    ///
    /// [`ContextMeter::measure_stored`]: crate::ContextMeter::measure_stored
    pub async fn context_usage(&self) -> Result<Option<ContextUsageView>, Error> {
        let (reply, answer) = oneshot::channel();
        send(
            &self.inner.control,
            Control::ContextUsage(reply),
            Inbox::Control,
        )?;
        let (meter, target) = receive(answer).await?;
        meter.measure(target).await
    }

    /// Measures again for the subscribers, because the profile itself changed. Without a
    /// subscriber nothing happens.
    ///
    /// # Errors
    ///
    /// `Busy` for a full control inbox and `Unavailable` once the actor stopped.
    pub fn refresh_context_usage(&self) -> Result<(), Error> {
        send(&self.inner.control, Control::MeasureUsage, Inbox::Control)
    }
}
