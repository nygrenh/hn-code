//! Every registered kind's sample body and record hash match their snapshot.
use crate::prelude::*;

use std::path::Path;

use id_base::{DeviceId, EventId, SessionId};
use time_base::Timestamp;

use super::max_bodies;
use super::snapshot::{check, rle_hex};
use crate::{Criticality, KindInfo, body::REGISTRY};

const HEADER: &str =
    "Encoded event bodies per kind: `<code> <name> <criticality> <encoding> = <hex>`.
`body` is the canonical postcard body; `record-hash` hashes a fixed header plus that body.
Repeats are `<byte>*<n>` or `(<hex>)*<n>`. Regenerate deliberately with
HN_CODE_UPDATE_SNAPSHOTS=1 cargo nextest run -p hn-code-event-records event_body_snapshots";

fn key(info: &KindInfo, encoding: &str) -> String {
    let criticality = match info.criticality() {
        Criticality::Critical => "critical",
        Criticality::NonCritical => "noncritical",
    };
    format!(
        "{:#06x} {} {criticality} {encoding}",
        info.kind().code(),
        info.name()
    )
}

#[test]
fn event_body_snapshots() {
    let link = ChainLink::after(
        SessionId::from_bytes([0x11; 16]),
        EventSeq::new(41).unwrap(),
        EventHash::from_bytes([0x22; 32]),
    )
    .unwrap();
    let meta = RecordMeta {
        event_id: EventId::from_bytes([0x33; 16]),
        occurred_at: Timestamp::UNIX_EPOCH,
        actor: Actor::Device(DeviceId::from_bytes([0x44; 32])),
    };
    let mut entries = Vec::new();
    let mut sampled = Vec::new();
    for body in max_bodies() {
        let info = body
            .kind()
            .info()
            .expect("sample body has a registered kind");
        sampled.push(info.kind());
        let encoded = EncodedRecord::encode(EventRecord::new(link, meta, &body).unwrap()).unwrap();
        entries.push((key(info, "body"), rle_hex(encoded.record().body_bytes())));
        entries.push((key(info, "record-hash"), rle_hex(encoded.hash().as_bytes())));
    }
    for info in REGISTRY {
        assert!(
            sampled.contains(&info.kind()),
            "{} has no sample body",
            info.name()
        );
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/event_bodies.txt");
    check(&path, HEADER, &entries);
}
