//! Codes of keyed invites, kept in memory only so a replay of the same idempotency key
//! returns the same code while the invite is open (S3-2 §3.2 `InviteCreated`).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, PoisonError},
};

use catalog::{INVITE_MAX_OPEN, InviteCode};
use id_base::InviteId;
use time_base::Timestamp;

/// Entries kept; the store allows at most `INVITE_MAX_OPEN` open invites at a time.
const MAX_CODES: usize = INVITE_MAX_OPEN as usize * 2;

type Codes = HashMap<InviteId, (InviteCode, Timestamp)>;

/// Invite codes by invite, until they expire, are used or are revoked.
#[derive(Default)]
pub(crate) struct InviteCodes(Mutex<Codes>);

impl std::fmt::Debug for InviteCodes {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("InviteCodes(<redacted>)")
    }
}

impl InviteCodes {
    fn lock(&self) -> MutexGuard<'_, Codes> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps `code` until `expires_at`; expired entries go first, then the soonest to expire.
    pub(crate) fn remember(
        &self,
        invite: InviteId,
        code: InviteCode,
        expires_at: Timestamp,
        now: Timestamp,
    ) {
        let mut codes = self.lock();
        codes.retain(|_, (_, expires)| *expires > now);
        while codes.len() >= MAX_CODES {
            let soonest = codes
                .iter()
                .min_by_key(|(_, (_, expires))| *expires)
                .map(|(id, _)| *id);
            let Some(id) = soonest else { break };
            codes.remove(&id);
        }
        codes.insert(invite, (code, expires_at));
    }

    /// The code of `invite` if it is still kept and unexpired at `now`.
    pub(crate) fn recall(&self, invite: InviteId, now: Timestamp) -> Option<InviteCode> {
        self.lock()
            .get(&invite)
            .filter(|(_, expires)| *expires > now)
            .map(|(code, _)| code.clone())
    }

    /// Drops the code of a used or revoked invite.
    pub(crate) fn forget(&self, invite: InviteId) {
        self.lock().remove(&invite);
    }
}
