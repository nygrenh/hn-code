//! The opening of a run, up to the first moment of computing.
use crate::prelude::*;

use frame_protocol::Message;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::timeout,
};

use super::{Run, Stop, files};

impl<'a, R, W> Run<'a, R, W>
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    /// Hands the script over and waits for the verdict; `None` lets it compute.
    pub(super) async fn check(&mut self) -> Result<Option<Stop>, Error> {
        let catalog = frame_protocol::Catalog {
            names: self.catalog.names().to_vec(),
            stubs: self.catalog.stubs().to_owned(),
        };
        let source = self.context.source().as_str();
        let files = self.context.files().map(files::start).transpose()?;
        timeout(
            self.limits.startup,
            self.wire
                .start(source, &catalog, files, self.limits.output_bytes),
        )
        .await
        .map_err(|error| {
            script_err!(Deadline, "the script helper did not start in time", error)
        })??;
        let verdict = timeout(self.limits.check, async {
            loop {
                let message = self.wire.receive().await?;
                if !matches!(message, Message::CheckDiagnostic { .. }) {
                    return Ok::<_, Error>(message);
                }
            }
        })
        .await;
        match verdict {
            Err(_elapsed) => Ok(Some(Stop::Failed(
                "checking the script took too long; split it into smaller scripts".to_owned(),
            ))),
            // The checker can run out of memory; the exit status says so.
            Ok(Err(error)) if error.kind() == ErrorKind::HelperLost => Ok(Some(Stop::Lost)),
            Ok(Err(error)) => Err(error),
            Ok(Ok(Message::ComputeReady)) => {
                let lease_ms = u32::try_from(self.limits.compute.as_millis()).map_err(|error| {
                    script_err!(Protocol, "the compute time is too long", error)
                })?;
                self.wire.send(Message::ComputeStart { lease_ms }).await?;
                self.clock.start();
                Ok(None)
            }
            Ok(Ok(Message::Terminal { diagnostic, .. })) => {
                self.wire.send(Message::TerminalAck).await?;
                Ok(Some(Stop::Raised(diagnostic.unwrap_or_default())))
            }
            Ok(Ok(_)) => Err(script_err!(Protocol, "the helper sent an unexpected frame")),
        }
    }
}
