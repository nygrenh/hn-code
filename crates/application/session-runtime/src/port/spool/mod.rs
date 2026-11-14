//! A session spool as the executor's [`OutputSpool`].
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{fmt, sync::Arc};

use agent::re_exports::{BoxFuture, OutputSpool};
use exec::SpooledOutput;

use crate::SessionSpool;

/// Delegates appends and publication; the actor discards the file after the commit.
pub(crate) struct SpoolHandle(pub(crate) Arc<dyn SessionSpool>);

impl fmt::Debug for SpoolHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SpoolHandle")
    }
}

impl OutputSpool for SpoolHandle {
    fn append(&self, chunk: Vec<u8>) -> BoxFuture<'_, Result<(), exec::Error>> {
        self.0.append(chunk)
    }

    fn publish(&self) -> BoxFuture<'_, Result<SpooledOutput, exec::Error>> {
        self.0.publish()
    }
}
