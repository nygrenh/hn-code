//! Closed two- or three-way choices. Variant order is append-only and frozen
//! per kind (S3-2 §6.1); a choice is never a positional bool.
use crate::prelude::*;

use serde::{Deserialize, Serialize};

/// Declares unit-only closed enums with the common derives.
macro_rules! choice {
    ($($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident),+ $(,)? })+) => {
        $(
            $(#[$meta])*
            #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
            pub enum $name {
                $($(#[$vmeta])* $variant),+
            }

            no_bounds!($name);
        )+
    };
}

choice! {
    /// Whether a response is an idempotent replay of an earlier success.
    Replayed {
        /// First commit.
        No,
        /// Stored response returned again.
        Yes,
    }
    /// Whether a paged push or read has more pages.
    Page {
        /// More pages follow.
        More,
        /// Final page.
        Last,
    }
    /// Archive flag.
    Archived {
        /// Active.
        No,
        /// Archived.
        Yes,
    }
    /// Whether a session actor is reachable.
    Availability {
        /// Running normally.
        Ok,
        /// Actor failed to open (S3-1 §2.2).
        Unavailable,
    }
    /// Whether a device row is the caller's own connection.
    IsSelf {
        /// Another device.
        No,
        /// This connection's device.
        Yes,
    }
    /// Whether a profile has a stored secret.
    HasSecret {
        /// No secret stored.
        No,
        /// A secret is stored (never sent).
        Yes,
    }
    /// Whether an uploaded digest was already a session blob.
    Present {
        /// Upload needed.
        No,
        /// Already present.
        Yes,
    }
    /// Whether a blob chunk is the last.
    End {
        /// More data follows.
        More,
        /// End of blob.
        Eof,
    }
    /// When a follow-up turn is delivered (D2.3).
    Delivery {
        /// Queued as the next turn.
        NextTurn,
        /// Delivered into the running turn at the next tool-round boundary.
        Steer,
    }
    /// Which deltas a session subscription receives.
    DeltaMode {
        /// Durable events only.
        Off,
        /// Block deltas.
        On,
        /// Block and tool-argument deltas.
        OnWithToolArgs,
    }
    /// Whether a session subscription stays live after replay.
    Follow {
        /// Replay, then live.
        Live,
        /// Replay, then `SubscriptionEnded{replay_complete}`.
        ReplayOnly,
    }
    /// Which approvals a listing returns.
    ApprovalFilter {
        /// Pending only.
        Pending,
        /// Recently resolved and pending.
        Recent,
    }
}
