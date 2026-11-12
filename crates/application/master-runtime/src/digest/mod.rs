//! Idempotency digests over validated domain commands, and invite code hashes.
use crate::prelude::*;

use catalog::{
    Actor, ActorKey, CommandDigest, CommandKind, INVITE_CODE_HASH_TAG, IdempotencyClaim,
    IdempotencyRef, InviteCode, InviteCodeHash, InviteCodeSalt,
};
use id_base::{IdempotencyKey, MasterId};
use integrity_base::{DomainTag, Sha256Hasher};
use time_base::Timestamp;

/// A command's idempotency identity: its kind and the digest of its fields.
///
/// Fields are length-prefixed, so different field splits never collide. Secrets are
/// never fed in.
#[derive(Debug)]
pub(crate) struct CommandIdentity {
    kind: CommandKind,
    hasher: Sha256Hasher,
}

impl CommandIdentity {
    pub(crate) fn new(kind: &'static str) -> Result<Self, Error> {
        let kind = CommandKind::try_from(kind)
            .map_err(|source| Error::catalog(source, "invalid command kind"))?;
        let mut hasher = Sha256Hasher::tagged(DomainTag::COMMAND_V1);
        field(&mut hasher, kind.as_str().as_bytes());
        Ok(Self { kind, hasher })
    }

    /// Adds one field.
    pub(crate) fn field(mut self, bytes: &[u8]) -> Self {
        field(&mut self.hasher, bytes);
        self
    }

    /// Adds an optional field, distinguishing absence from an empty value.
    pub(crate) fn optional(self, bytes: Option<&[u8]>) -> Self {
        match bytes {
            None => self.field(&[0]),
            Some(bytes) => self.field(&[1]).field(bytes),
        }
    }

    /// Returns the claim of a first run.
    pub(crate) fn claim(self, reference: IdempotencyRef, at: Timestamp) -> IdempotencyClaim {
        let (command_kind, digest) = self.finish();
        IdempotencyClaim {
            reference,
            command_kind,
            digest,
            created_at: at,
        }
    }

    /// Returns the kind and digest without consuming the identity.
    pub(crate) fn peek(&self) -> (CommandKind, CommandDigest) {
        let digest = CommandDigest::from_bytes(self.hasher.clone().finalize().into_bytes());
        (self.kind.clone(), digest)
    }

    pub(crate) fn finish(self) -> (CommandKind, CommandDigest) {
        let digest = CommandDigest::from_bytes(self.hasher.finalize().into_bytes());
        (self.kind, digest)
    }
}

/// The idempotency record key of `actor`'s `key` on this master.
pub(crate) fn reference(actor: Actor, master: MasterId, key: IdempotencyKey) -> IdempotencyRef {
    IdempotencyRef {
        actor_key: ActorKey::of(actor, master),
        key,
    }
}

/// `SHA-256(INVITE_CODE_HASH_TAG ‖ salt ‖ code)`.
pub(crate) fn invite_code_hash(salt: &InviteCodeSalt, code: &InviteCode) -> InviteCodeHash {
    let mut hasher = Sha256Hasher::new();
    hasher.update(INVITE_CODE_HASH_TAG);
    hasher.update(salt.as_bytes());
    hasher.update(code.as_bytes());
    InviteCodeHash::from_bytes(hasher.finalize().into_bytes())
}

fn field(hasher: &mut Sha256Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}
