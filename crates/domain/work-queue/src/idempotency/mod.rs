//! The idempotency digest over validated domain commands, never over DTOs.
use crate::prelude::*;

use std::fmt;

use integrity_base::{DIGEST_LEN, Sha256Hasher};

mod encode;

/// The domain-separation prefix hashed first.
const COMMAND_DIGEST_PREFIX: &[u8] = b"tau:command:v1\0";

// One-byte field framing, so that no two field sequences hash the same input.
const FIELD_BYTES: u8 = 1;
const FIELD_UINT: u8 = 2;
const FIELD_ABSENT: u8 = 3;

text_enum!(
    /// The queue command kinds stored in `idempotency.command_kind`.
    CommandKind, "command_kind" {
        /// Enqueue.
        Enqueue = "enqueue",
        /// Retry.
        Retry = "retry",
        /// Move a queued item.
        MoveItem = "move_item",
        /// Replace a queued item's payload.
        ReplaceItem = "replace_item",
        /// Change a queued item's options.
        SetItemOptions = "set_item_options",
        /// Cancel a queued item.
        CancelItem = "cancel_item",
        /// Stop.
        Stop = "stop",
        /// Rename.
        SetTitle = "set_title",
    }
);

/// A digest identifying one command, compared when an idempotency key repeats.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub struct CommandDigest([u8; DIGEST_LEN]);

impl CommandDigest {
    /// Wraps stored digest bytes.
    pub const fn from_bytes(bytes: [u8; DIGEST_LEN]) -> Self {
        Self(bytes)
    }

    /// Borrows the digest bytes.
    pub const fn as_bytes(&self) -> &[u8; DIGEST_LEN] {
        &self.0
    }
}

impl fmt::Display for CommandDigest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0
            .iter()
            .try_for_each(|byte| write!(formatter, "{byte:02x}"))
    }
}

impl fmt::Debug for CommandDigest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "CommandDigest({self})")
    }
}

/// Builds a [`CommandDigest`] from typed fields.
///
/// The field encoding is frozen. Crates with their own idempotent commands
/// (approvals, catalog) use this with their own kind text. Never feed a
/// secret, a server-generated id, a timestamp or the actor: a replay must
/// produce the same digest, and the actor is part of the record's key.
#[derive(Clone, Debug)]
pub struct CommandDigestBuilder(Sha256Hasher);

impl CommandDigestBuilder {
    /// Starts a digest for the command kind `kind`.
    pub fn new(kind: &str) -> Self {
        let mut hasher = Sha256Hasher::new();
        hasher.update(COMMAND_DIGEST_PREFIX);
        let mut builder = Self(hasher);
        builder.text(kind);
        builder
    }

    /// Appends a length-framed byte string.
    pub fn bytes(&mut self, bytes: &[u8]) -> &mut Self {
        let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        self.0.update(&[FIELD_BYTES]);
        self.0.update(&len.to_be_bytes());
        self.0.update(bytes);
        self
    }

    /// Appends a text field.
    pub fn text(&mut self, text: &str) -> &mut Self {
        self.bytes(text.as_bytes())
    }

    /// Appends an unsigned integer field.
    pub fn uint(&mut self, value: u64) -> &mut Self {
        self.0.update(&[FIELD_UINT]);
        self.0.update(&value.to_be_bytes());
        self
    }

    /// Appends the absence of an optional field.
    pub fn absent(&mut self) -> &mut Self {
        self.0.update(&[FIELD_ABSENT]);
        self
    }

    /// Finishes the digest.
    pub fn finish(self) -> CommandDigest {
        CommandDigest(self.0.finalize().into_bytes())
    }
}

impl WorkCommand {
    /// Returns the command kind.
    pub fn kind(&self) -> CommandKind {
        match self {
            Self::Enqueue(_) => CommandKind::Enqueue,
            Self::Retry(_) => CommandKind::Retry,
            Self::Edit(EditCommand::Move { .. }) => CommandKind::MoveItem,
            Self::Edit(EditCommand::Replace { .. }) => CommandKind::ReplaceItem,
            Self::Edit(EditCommand::SetOptions { .. }) => CommandKind::SetItemOptions,
            Self::Edit(EditCommand::Cancel { .. }) => CommandKind::CancelItem,
            Self::Stop(_) => CommandKind::Stop,
            Self::SetTitle(_) => CommandKind::SetTitle,
        }
    }

    /// Returns the digest of everything the client chose.
    pub fn digest(&self) -> CommandDigest {
        let mut builder = CommandDigestBuilder::new(self.kind().as_str());
        encode::command(&mut builder, self);
        builder.finish()
    }
}
