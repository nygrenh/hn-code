//! Read-only requests for a session's scratch folder: `ListScratch` and `ReadScratch`.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use folder::ScratchListing;
use integrity_base::BlobDigest;
use master_runtime::ScratchRange;
use protocol::{Kind, ListScratch, ReadScratch, ScratchPage, ServerBody, WireBytes, WireError};

use super::{blob::max_chunk, failed, fits};
use crate::{
    conn::Conn,
    wire::{errors::malformed_request, outbound},
};

pub(super) async fn list(conn: &Conn, body: ListScratch) -> Result<ServerBody, WireError> {
    let listing = conn
        .shared
        .runtime
        .list_scratch(
            body.session_id,
            body.path,
            body.after.map(WireBytes::into_vec),
            usize::from(body.limit),
        )
        .await
        .map_err(failed(conn, Kind::LIST_SCRATCH))?;
    let mut kept = listing.entries().len();
    let mut page = page_of(&listing, kept);
    while kept > 1 && !fits(conn, ServerBody::ScratchPage(page.clone())) {
        kept /= 2;
        page = page_of(&listing, kept);
    }
    Ok(ServerBody::ScratchPage(page))
}

/// The first `kept` entries; the cursor is the exact name of the last one.
fn page_of(listing: &ScratchListing, kept: usize) -> ScratchPage {
    let entries = listing.entries().iter().take(kept);
    let more = listing.has_more() || kept < listing.entries().len();
    let last = entries.clone().next_back().filter(|_last| more);
    ScratchPage {
        next: last.map(|last| WireBytes::new(last.name().as_encoded_bytes().to_vec())),
        entries: entries.map(outbound::scratch_entry).collect(),
    }
}

pub(super) async fn read(conn: &Conn, body: ReadScratch) -> Result<ServerBody, WireError> {
    if usize::try_from(body.len).is_ok_and(|len| len > max_chunk(conn)) {
        return Err(malformed_request("len"));
    }
    let range = ScratchRange {
        path: body.path,
        offset: body.offset,
        len: body.len,
        stamp: body
            .stamp
            .map(|stamp| BlobDigest::from_bytes(stamp.into_bytes())),
    };
    let part = conn
        .shared
        .runtime
        .read_scratch(body.session_id, range)
        .await
        .map_err(failed(conn, Kind::READ_SCRATCH))?;
    Ok(ServerBody::ScratchChunk(outbound::scratch_chunk(part)))
}
