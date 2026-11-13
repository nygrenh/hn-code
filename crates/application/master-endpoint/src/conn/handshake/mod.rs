//! The Noise XX responder with the master-bound prologue (S3-2 §1.2).
use crate::prelude::*;

use std::time::Instant;

use crypto::NoiseKeyPair;
use secure_channel::{SecureChannel, ServerConfig, ServerHandshake};
use transport_base::RawMessage;

use crate::transport::{RawReader, RawWriter, RecvOutcome};

/// Runs the three handshake messages before `deadline`. Any failure means close without
/// an app frame; a wrong prologue (another `MasterId`) fails message 3.
pub(crate) async fn respond(
    key: &NoiseKeyPair,
    reader: &mut dyn RawReader,
    writer: &mut dyn RawWriter,
    deadline: Instant,
) -> Result<SecureChannel, Error> {
    let mut handshake = ServerHandshake::new(ServerConfig::new(key.clone()))
        .map_err(|source| master_endpoint_err!(Handshake, "handshake not started", source))?;
    let first = receive(reader, deadline).await?;
    let second = handshake
        .receive(first.as_bytes())
        .map_err(|source| master_endpoint_err!(Handshake, "handshake message 1 rejected", source))?
        .ok_or_else(|| master_endpoint_err!(Handshake, "handshake produced no reply"))?;
    writer
        .send_until(RawMessage::from_vec(second), deadline)
        .await?;
    let third = receive(reader, deadline).await?;
    let done = handshake.receive(third.as_bytes()).map_err(|source| {
        master_endpoint_err!(Handshake, "handshake message 3 rejected", source)
    })?;
    if done.is_some() {
        return Err(master_endpoint_err!(Handshake, "handshake did not finish"));
    }
    handshake
        .finish()
        .map_err(|source| master_endpoint_err!(Handshake, "handshake not finished", source))
}

async fn receive(reader: &mut dyn RawReader, deadline: Instant) -> Result<RawMessage, Error> {
    match reader.recv_until(deadline).await {
        RecvOutcome::Message(message) => Ok(message),
        RecvOutcome::Closed => Err(master_endpoint_err!(
            Handshake,
            "peer closed during the handshake"
        )),
        RecvOutcome::TimedOut => Err(master_endpoint_err!(Timeout, "handshake deadline expired")),
    }
}
