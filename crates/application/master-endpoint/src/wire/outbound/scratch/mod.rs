//! Entries and parts of a scratch folder to wire DTOs.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::time::SystemTime;

use folder::{EntryKind, ScratchEntry};
use master_runtime::ScratchPart;
use protocol::{
    End, MAX_SCRATCH_NAME, ScratchChunk, ScratchEntryW, ScratchKind, ScratchNameW, UnixMillis,
    WireBytes, WireDigest,
};

pub(crate) fn scratch_entry(entry: &ScratchEntry) -> ScratchEntryW {
    let exact = entry
        .name()
        .to_str()
        .filter(|name| name.len() <= MAX_SCRATCH_NAME);
    let (name, form) = match exact {
        Some(name) => (name.to_owned(), ScratchNameW::Exact),
        None => {
            let mut name = entry.name().to_string_lossy().into_owned();
            name.truncate(name.floor_char_boundary(MAX_SCRATCH_NAME));
            (name, ScratchNameW::Unusable)
        }
    };
    ScratchEntryW {
        name,
        form,
        kind: match entry.kind() {
            EntryKind::File => ScratchKind::FILE,
            EntryKind::Directory => ScratchKind::FOLDER,
            EntryKind::Symlink => ScratchKind::LINK,
            EntryKind::Other => ScratchKind::OTHER,
        },
        is_link: entry.is_link(),
        size: entry.size(),
        modified_ms: entry.modified().and_then(modified),
    }
}

fn modified(time: SystemTime) -> Option<UnixMillis> {
    let millis = match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_millis()).ok(),
        Err(before) => i64::try_from(before.duration().as_millis())
            .ok()
            .map(|millis| -millis),
    };
    millis.map(UnixMillis)
}

pub(crate) fn scratch_chunk(part: ScratchPart) -> ScratchChunk {
    let read = part.offset.saturating_add(part.data.len() as u64);
    ScratchChunk {
        offset: part.offset,
        total_size: part.total_size,
        stamp: WireDigest::from_bytes(*part.stamp.as_bytes()),
        data: WireBytes::new(part.data),
        end: if read >= part.total_size {
            End::Eof
        } else {
            End::More
        },
    }
}
