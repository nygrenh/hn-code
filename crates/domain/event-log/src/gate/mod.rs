//! Projection gating for unknown kinds (S3-3 §4.5).
use crate::prelude::*;

use event_records::{Criticality, EventKind, EventRecord, KindClass};

/// What a projecting reader does with one verified record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Admission {
    /// A known kind: project it.
    Project,
    /// An unknown non-critical kind: keep it, do not project it.
    Skip,
    /// The first unknown critical kind: projection stops before `seq`; the
    /// reader raises `UpgradeRequired`.
    UpgradeRequired {
        /// The record that froze projection.
        seq: EventSeq,
        /// Its kind.
        kind: EventKind,
    },
    /// Projection is frozen; keep and verify the record only.
    Frozen,
}

/// Tracks whether projection is frozen by an unknown critical kind.
///
/// Records after the freeze are still stored and verified. A client that
/// upgrades re-projects from its stored records with a fresh gate.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ProjectionGate {
    frozen_at: Option<(EventSeq, EventKind)>,
}

impl ProjectionGate {
    /// A gate that has not frozen.
    pub const fn new() -> Self {
        Self { frozen_at: None }
    }

    /// Classifies the next verified record, in chain order.
    pub fn admit(&mut self, record: &EventRecord) -> Admission {
        if self.frozen_at.is_some() {
            return Admission::Frozen;
        }
        match record.kind_class() {
            KindClass::Known(_) => Admission::Project,
            KindClass::Unknown {
                criticality: Criticality::NonCritical,
            } => Admission::Skip,
            KindClass::Unknown {
                criticality: Criticality::Critical,
            } => {
                self.frozen_at = Some((record.seq(), record.kind()));
                Admission::UpgradeRequired {
                    seq: record.seq(),
                    kind: record.kind(),
                }
            }
        }
    }

    /// The record that froze projection, if any.
    pub const fn frozen_at(&self) -> Option<(EventSeq, EventKind)> {
        self.frozen_at
    }
}
