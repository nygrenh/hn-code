//! Counters: change sequence, cursors, versions and revisions.
use crate::prelude::*;

seq_newtype!(
    /// A position in the master-wide catalog change counter (S3-3 §2.3).
    ChangeSeq,
    "change_seq",
    1
);
seq_newtype!(
    /// A reader's position in a catalog feed; `MIN` means "from the beginning".
    FeedCursor,
    "feed_cursor",
    0
);
seq_newtype!(
    /// The highest pruned tombstone seq; a cursor below it needs a snapshot.
    TombstoneFloor,
    "tombstone_floor",
    0
);
seq_newtype!(
    /// `session_state.summary_version` mirrored by an index row.
    SummaryVersion,
    "summary_version",
    1
);
seq_newtype!(
    /// The session event seq an index row reflects.
    HeadSeq,
    "indexed_through_seq",
    1
);
seq_newtype!(
    /// An optimistic-concurrency revision of a project or profile.
    Revision,
    "revision",
    1
);
seq_newtype!(
    /// The master's startup counter.
    BootEpoch,
    "boot_epoch",
    0
);

impl SummaryVersion {
    /// The guard of S3-3 §8: only a strictly newer version may replace the index
    /// row, so older and repeated updates are dropped.
    #[must_use]
    pub fn supersedes(self, current: Self) -> bool {
        self > current
    }
}

impl TombstoneFloor {
    /// Returns the floor after pruning through `pruned`; it never moves backwards.
    #[must_use]
    pub fn advanced_to(self, pruned: ChangeSeq) -> Self {
        Self(self.0.max(pruned.get()))
    }
}

impl From<ChangeSeq> for FeedCursor {
    fn from(seq: ChangeSeq) -> Self {
        Self(seq.get())
    }
}
