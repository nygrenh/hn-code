//! Cancellation racing for provider I/O.
use crate::prelude::*;

use futures_util::future::{Either, select};
use runtime_base::CancellationToken;
use std::{future::Future, pin::pin};

/// Runs `future` until it completes or `cancel` fires.
///
/// An already fired token still lets a ready future win the first poll. On
/// cancellation `future` is dropped, which for a `reqwest` call closes the
/// connection; no task outlives the call. The caller owns deadlines.
///
/// # Errors
///
/// Returns [`ErrorKind::Cancelled`] when the token fires first.
///
/// ```
/// use hn_code_agent_http_base::{ErrorKind, re_exports::CancellationToken, until_cancelled};
///
/// # futures_util::FutureExt::now_or_never(async {
/// let cancel = CancellationToken::new();
/// cancel.cancel();
/// let error = until_cancelled(&cancel, std::future::pending::<()>()).await.unwrap_err();
/// assert_eq!(error.kind(), ErrorKind::Cancelled);
/// # });
/// ```
pub async fn until_cancelled<F: Future>(
    cancel: &CancellationToken,
    future: F,
) -> Result<F::Output, Error> {
    let future = pin!(future);
    let cancelled = pin!(cancel.cancelled());
    match select(future, cancelled).await {
        Either::Left((output, _)) => Ok(output),
        Either::Right(((), _)) => Err(agent_http_err!(Cancelled, "provider request was cancelled")),
    }
}
