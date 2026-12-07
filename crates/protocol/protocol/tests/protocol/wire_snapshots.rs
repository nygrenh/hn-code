//! Every kind's sample body, encoded with both codecs, matches its snapshot.
use std::path::Path;

use hn_code_protocol::*;

use crate::bodies::client_bodies;
use crate::common::{json_body, postcard_body};
use crate::server_bodies::server_bodies;
use crate::snapshot::{check, rle_hex};

const HEADER: &str = "Encoded wire bodies per kind: `<code> <name> <direction> <codec> = <hex>`.
Repeats are `<byte>*<n>` or `(<hex>)*<n>`. Regenerate deliberately with
HN_CODE_UPDATE_SNAPSHOTS=1 cargo nextest run -p hn-code-protocol wire_body_snapshots";

fn key(body: &Body, codec: &str) -> String {
    let kind = body.kind();
    let name = kind.info().map_or("unregistered", |info| info.name);
    let direction = match body.direction() {
        Direction::ClientToServer => "c2s",
        Direction::ServerToClient => "s2c",
    };
    format!("{:#06x} {name} {direction} {codec}", kind.get())
}

#[test]
fn wire_body_snapshots() {
    let bodies = client_bodies()
        .into_iter()
        .map(Body::from)
        .chain(server_bodies().into_iter().map(Body::from));
    let mut entries = Vec::new();
    let mut sampled = Vec::new();
    for body in bodies {
        sampled.push((body.kind(), body.direction()));
        entries.push((key(&body, "postcard"), rle_hex(&postcard_body(&body))));
        entries.push((key(&body, "json"), rle_hex(&json_body(&body))));
    }
    for info in KINDS {
        for direction in [Direction::ClientToServer, Direction::ServerToClient] {
            assert!(
                !info.direction.allows(direction) || sampled.contains(&(info.kind, direction)),
                "{} has no sample body {direction:?}",
                info.name
            );
        }
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/wire_bodies.txt");
    check(&path, HEADER, &entries);
}
