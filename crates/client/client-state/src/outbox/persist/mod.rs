//! The stored form of an outbox entry: its request body without upload, as
//! `kind (u16 BE) ‖ postcard body`. Read back through the same bounds as on send.
use crate::prelude::*;

use id_base::{IdempotencyKey, MasterId};
use protocol::{ClientBody, Kind, Validate};

use crate::ports::MAX_OUTBOX_PAYLOAD_BYTES;
use crate::view::Mutation;
use crate::wire::intent_in::stored_mutation;
use crate::wire::intent_out::mutation_body;

/// The payload of a storable change; `None` keeps it in memory only: a kind that
/// may carry a secret, or text too long to fit inline or within the bound.
pub(crate) fn encode_payload(mutation: &Mutation, key: IdempotencyKey) -> Option<Vec<u8>> {
    if !mutation.storable() {
        return None;
    }
    let body = mutation_body(mutation, key, None).ok()?;
    body.validate().ok()?;
    let mut payload = body.kind().get().to_be_bytes().to_vec();
    let encoded = postcard::to_allocvec(&body).ok()?;
    payload.extend_from_slice(&encoded);
    (payload.len() <= MAX_OUTBOX_PAYLOAD_BYTES).then_some(payload)
}

/// The change a stored payload of `master` holds under `key`.
///
/// # Errors
///
/// [`ErrorKind::Invalid`] naming `payload` for bytes this build cannot read back,
/// a body out of bounds, or a key that differs from the stored one.
pub(crate) fn decode_payload(
    master: MasterId,
    key: IdempotencyKey,
    payload: &[u8],
) -> Result<Mutation, Error> {
    let invalid = || client_state_err!(Invalid { field: "payload" }, "stored change is unreadable");
    let (kind, body) = payload.split_first_chunk::<2>().ok_or_else(invalid)?;
    let kind = Kind::new(u16::from_be_bytes(*kind));
    let mut deserializer = postcard::Deserializer::from_bytes(body);
    let body = ClientBody::deserialize_kind(kind, &mut deserializer)
        .map_err(|_error| invalid())?
        .ok_or_else(invalid)?;
    let rest = deserializer.finalize().map_err(|_error| invalid())?;
    if !rest.is_empty() || body.validate().is_err() {
        return Err(invalid());
    }
    match stored_mutation(master, body) {
        Some((mutation, stored_key)) if stored_key == key && mutation.storable() => Ok(mutation),
        _ => Err(invalid()),
    }
}
