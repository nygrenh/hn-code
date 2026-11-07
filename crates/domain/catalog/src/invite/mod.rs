//! Pairing invites: validity, expiry, single use and attempt limits (S3-1 §7.3).
use crate::prelude::*;

use std::time::Duration;

use id_base::InviteId;

use crate::CatalogLimit;

pub use secret::{INVITE_CODE_HASH_TAG, InviteCode, InviteCodeHash, InviteCodeSalt};

mod secret;

/// Wrong codes an invite tolerates before it is invalidated.
pub const INVITE_MAX_ATTEMPTS: u8 = 5;
/// Open, unexpired invites allowed at once.
pub const INVITE_MAX_OPEN: u32 = 16;
/// The longest lifetime of an invite.
pub const INVITE_MAX_TTL: Duration = Duration::from_secs(900);
/// How long unused, dead invites stay after their expiry; used ones stay forever.
pub const INVITE_RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);

const INVITE_MIN_TTL: Duration = Duration::from_secs(60);

text_newtype!(
    /// A free-form invite label; may be empty.
    InviteLabel,
    "invite_label",
    0,
    64
);

/// Wrong-code attempts left on an invite.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InviteAttempts(u8);

/// A requested invite lifetime.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InviteTtl(Duration);

/// The stored invite state. "Expired" is time-derived and never stored.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum InviteState {
    /// Can be redeemed until it expires.
    Open,
    /// Redeemed.
    Used {
        /// When it was redeemed.
        at: Timestamp,
        /// The device it paired.
        device: DeviceId,
    },
    /// Invalidated by wrong codes.
    Exhausted,
    /// Revoked before use.
    Cancelled,
}

/// The state of an invite at a given time.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum InviteStatus {
    /// Can be redeemed.
    Open,
    /// Open but past `expires_at`.
    Expired,
    /// Already redeemed.
    Used,
    /// Invalidated by wrong codes.
    Exhausted,
    /// Revoked before use.
    Cancelled,
}

/// Why a redeem attempt failed. The wire reports all of these as one uniform
/// `pairing_rejected`, so they must stay out of client-visible text.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum InviteRejection {
    /// The invite expired.
    Expired,
    /// The invite was already used.
    Used,
    /// The invite ran out of attempts.
    Exhausted,
    /// The invite was cancelled.
    Cancelled,
    /// The code is wrong; this burned one attempt.
    WrongCode,
}

/// The fields of an invite being created.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewInvite {
    /// Invite id.
    pub invite_id: InviteId,
    /// Per-invite salt.
    pub salt: InviteCodeSalt,
    /// Salted code hash.
    pub code_hash: InviteCodeHash,
    /// Free-form label.
    pub label: InviteLabel,
    /// Who created it.
    pub created_by: Actor,
    /// When it was created.
    pub created_at: Timestamp,
    /// Requested lifetime.
    pub ttl: InviteTtl,
}

/// The fields of an [`Invite`], validated together on construction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InviteParts {
    /// Invite id.
    pub invite_id: InviteId,
    /// Per-invite salt.
    pub salt: InviteCodeSalt,
    /// Salted code hash.
    pub code_hash: InviteCodeHash,
    /// Free-form label.
    pub label: InviteLabel,
    /// Who created it.
    pub created_by: Actor,
    /// When it was created.
    pub created_at: Timestamp,
    /// When it stops being redeemable.
    pub expires_at: Timestamp,
    /// Wrong-code attempts left.
    pub attempts_left: InviteAttempts,
    /// Stored state.
    pub state: InviteState,
}

/// A validated invite.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Invite {
    parts: InviteParts,
}

impl InviteAttempts {
    /// A new invite's allowance.
    pub const FULL: Self = Self(INVITE_MAX_ATTEMPTS);

    /// Returns the count.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for InviteAttempts {
    type Error = Error;

    fn try_from(value: u8) -> Result<Self, Error> {
        if value <= INVITE_MAX_ATTEMPTS {
            Ok(Self(value))
        } else {
            Err(catalog_err!(
                Invalid {
                    field: "attempts_left"
                },
                "invite attempts are above the limit"
            ))
        }
    }
}

impl InviteTtl {
    /// Returns the lifetime.
    #[must_use]
    pub const fn duration(self) -> Duration {
        self.0
    }
}

impl TryFrom<Duration> for InviteTtl {
    type Error = Error;

    fn try_from(value: Duration) -> Result<Self, Error> {
        if (INVITE_MIN_TTL..=INVITE_MAX_TTL).contains(&value) {
            Ok(Self(value))
        } else {
            Err(catalog_err!(
                Invalid { field: "ttl" },
                "invite lifetime is out of range"
            ))
        }
    }
}

impl Invite {
    /// Creates an open invite with the full attempt allowance.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Invalid`] on `ttl` when the expiry is not representable.
    pub fn create(new: NewInvite) -> Result<Self, Error> {
        let expires_at = new
            .created_at
            .checked_add(new.ttl.duration())
            .ok_or_else(|| {
                catalog_err!(Invalid { field: "ttl" }, "invite expiry is out of range")
            })?;
        Ok(Self {
            parts: InviteParts {
                invite_id: new.invite_id,
                salt: new.salt,
                code_hash: new.code_hash,
                label: new.label,
                created_by: new.created_by,
                created_at: new.created_at,
                expires_at,
                attempts_left: InviteAttempts::FULL,
                state: InviteState::Open,
            },
        })
    }

    /// Validates a stored invite.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Corrupt`] when the lifetime is outside the 15 minute
    /// window, an exhausted invite has attempts left, or an open one has none.
    pub fn from_parts(parts: InviteParts) -> Result<Self, Error> {
        if parts.expires_at <= parts.created_at
            || parts.expires_at.saturating_duration_since(parts.created_at) > INVITE_MAX_TTL
        {
            return Err(corrupt("invite lifetime is outside the allowed window"));
        }
        let attempts = parts.attempts_left.get();
        match parts.state {
            InviteState::Exhausted if attempts != 0 => {
                Err(corrupt("exhausted invite has attempts left"))
            }
            InviteState::Open if attempts == 0 => Err(corrupt("open invite has no attempts left")),
            _ => Ok(Self { parts }),
        }
    }

    /// Returns the validated fields.
    #[must_use]
    pub const fn parts(&self) -> &InviteParts {
        &self.parts
    }

    /// Returns the validated fields by value.
    #[must_use]
    pub fn into_parts(self) -> InviteParts {
        self.parts
    }

    /// Returns the state at `now`; an open invite is expired from `expires_at` on.
    #[must_use]
    pub fn status(&self, now: Timestamp) -> InviteStatus {
        match self.parts.state {
            InviteState::Open if self.parts.expires_at <= now => InviteStatus::Expired,
            InviteState::Open => InviteStatus::Open,
            InviteState::Used { .. } => InviteStatus::Used,
            InviteState::Exhausted => InviteStatus::Exhausted,
            InviteState::Cancelled => InviteStatus::Cancelled,
        }
    }

    /// Attempts to redeem. A correct code marks the invite used by `device`. A wrong
    /// code burns one attempt and exhausts the invite at zero. A dead invite is not
    /// changed, so a rejection only writes when it is [`InviteRejection::WrongCode`].
    ///
    /// # Errors
    ///
    /// Returns the [`InviteRejection`], a durable outcome rather than a failure.
    pub fn redeem(
        &mut self,
        presented: &InviteCodeHash,
        device: DeviceId,
        now: Timestamp,
    ) -> Result<(), InviteRejection> {
        match self.status(now) {
            InviteStatus::Open => {}
            InviteStatus::Expired => return Err(InviteRejection::Expired),
            InviteStatus::Used => return Err(InviteRejection::Used),
            InviteStatus::Exhausted => return Err(InviteRejection::Exhausted),
            InviteStatus::Cancelled => return Err(InviteRejection::Cancelled),
        }
        if *presented == self.parts.code_hash {
            self.parts.state = InviteState::Used { at: now, device };
            return Ok(());
        }
        let left = self.parts.attempts_left.get().saturating_sub(1);
        self.parts.attempts_left = InviteAttempts(left);
        if left == 0 {
            self.parts.state = InviteState::Exhausted;
        }
        Err(InviteRejection::WrongCode)
    }

    /// Cancels an invite that can still be redeemed; otherwise this is a no-op.
    pub fn cancel(&mut self, now: Timestamp) {
        if self.status(now) == InviteStatus::Open {
            self.parts.state = InviteState::Cancelled;
        }
    }

    /// Returns whether retention allows deleting this invite at `now`.
    #[must_use]
    pub fn is_prunable(&self, now: Timestamp) -> bool {
        !matches!(self.parts.state, InviteState::Used { .. })
            && now.saturating_duration_since(self.parts.expires_at) >= INVITE_RETENTION
    }
}

/// Checks the bound on open, unexpired invites before creating another.
///
/// # Errors
///
/// Returns [`ErrorKind::LimitExceeded`] with [`CatalogLimit::Invites`].
pub fn ensure_invite_capacity(open_unexpired: u32) -> Result<(), Error> {
    if open_unexpired >= INVITE_MAX_OPEN {
        return Err(catalog_err!(
            LimitExceeded {
                limit: CatalogLimit::Invites
            },
            "too many open invites"
        ));
    }
    Ok(())
}

fn corrupt(detail: &'static str) -> Error {
    catalog_err!(
        Corrupt {
            entity: CatalogEntity::Invite,
            detail
        },
        detail
    )
}
