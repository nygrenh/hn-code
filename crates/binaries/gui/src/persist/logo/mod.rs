//! The logo's memory on disk: a GUI-local DTO, converted explicitly.
use crate::prelude::*;

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::Path;

use client_logo::{Ambient, Day, Family, Memory, Moment, Seed, Seen, Stamp, Tier, VariantId};
use serde::{Deserialize, Serialize};

const VERSION: u16 = 1;
const MAX_BYTES: u64 = 64 * 1024;

#[derive(Debug, Deserialize, Serialize)]
struct StoredSeen {
    id: String,
    count: u32,
    last: u64,
}

#[derive(Debug, Deserialize, Serialize)]
struct StoredLogo {
    version: u16,
    seed: u64,
    plays: u64,
    seen: Vec<StoredSeen>,
    recent: BTreeMap<String, Vec<String>>,
    tiers: BTreeMap<String, u64>,
    ambient_day: i64,
    ambient_count: u8,
    launched: Option<i64>,
    denied: Option<u64>,
    root: Option<String>,
}

impl From<&Memory> for StoredLogo {
    fn from(memory: &Memory) -> Self {
        Self {
            version: VERSION,
            seed: memory.seed.0,
            plays: memory.plays,
            seen: memory
                .seen
                .iter()
                .map(|(id, seen)| StoredSeen {
                    id: id.name().to_owned(),
                    count: seen.count,
                    last: seen.last.secs(),
                })
                .collect(),
            recent: memory
                .recent
                .iter()
                .map(|(moment, ids)| {
                    let ids = ids.iter().map(|id| id.name().to_owned()).collect();
                    (moment.name().to_owned(), ids)
                })
                .collect(),
            tiers: memory
                .tiers
                .iter()
                .map(|(tier, at)| (tier.name().to_owned(), at.secs()))
                .collect(),
            ambient_day: memory.ambient.day.number(),
            ambient_count: memory.ambient.count,
            launched: memory.launched.map(Day::number),
            denied: memory.denied.map(Stamp::secs),
            root: memory.root.map(|family| family.name().to_owned()),
        }
    }
}

/// Names this build no longer has are forgotten.
impl From<&StoredLogo> for Memory {
    fn from(stored: &StoredLogo) -> Self {
        let tier = |name: &str| Tier::ALL.into_iter().find(|t| t.name() == name);
        let moment = |name: &str| Moment::ALL.into_iter().find(|m| m.name() == name);
        Self {
            seed: Seed(stored.seed),
            plays: stored.plays,
            seen: stored
                .seen
                .iter()
                .filter_map(|seen| {
                    let id = VariantId::find(&seen.id)?;
                    let kept = Seen {
                        count: seen.count,
                        last: Stamp::new(seen.last),
                    };
                    Some((id, kept))
                })
                .collect(),
            recent: stored
                .recent
                .iter()
                .filter_map(|(name, ids)| {
                    let ids = ids.iter().filter_map(|id| VariantId::find(id)).collect();
                    Some((moment(name)?, ids))
                })
                .collect(),
            tiers: stored
                .tiers
                .iter()
                .filter_map(|(name, at)| Some((tier(name)?, Stamp::new(*at))))
                .collect(),
            ambient: Ambient {
                day: Day::new(stored.ambient_day),
                count: stored.ambient_count,
            },
            launched: stored.launched.map(Day::new),
            denied: stored.denied.map(Stamp::new),
            root: [Family::Command, Family::Login]
                .into_iter()
                .find(|family| stored.root.as_deref() == Some(family.name())),
        }
    }
}

/// The memory at `path`; a missing or unreadable file starts over with `seed`.
///
/// Blocks on file I/O; call it before the event loop starts.
pub(crate) fn load(path: &Path, seed: Seed) -> Memory {
    let fresh = Memory {
        seed,
        ..Memory::default()
    };
    let mut bytes = Vec::new();
    let read =
        std::fs::File::open(path).and_then(|file| file.take(MAX_BYTES).read_to_end(&mut bytes));
    if let Err(error) = read {
        if error.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(%error, "logo memory not read");
        }
        return fresh;
    }
    match serde_json::from_slice::<StoredLogo>(&bytes) {
        Ok(stored) if stored.version == VERSION => Memory::from(&stored),
        Ok(_) | Err(_) => {
            tracing::warn!("logo memory is unreadable; starting over");
            fresh
        }
    }
}

/// Replaces the file at `path`. Blocking.
///
/// # Errors
///
/// [`ErrorKind::LocalState`] when encoding or the atomic replacement fails.
pub(crate) fn save(path: &Path, memory: &Memory) -> Result<(), Error> {
    let bytes = serde_json::to_vec(&StoredLogo::from(memory))
        .map_err(|error| gui_err!(LocalState, "logo memory could not be encoded", error))?;
    super::file::replace(path, &bytes)
}
