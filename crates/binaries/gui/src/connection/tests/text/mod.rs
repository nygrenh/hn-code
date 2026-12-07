//! Human times and master names in sentences.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::Timestamp;

use crate::connection::{master_place, master_subject};

use client_present::re_exports::UtcOffset;

fn when(at: Timestamp, now: Timestamp) -> String {
    client_present::when(now, at, UtcOffset::UTC)
}
fn expires(at: Timestamp, now: Timestamp) -> String {
    client_present::expires(now, at, UtcOffset::UTC)
}
fn absolute(at: Timestamp) -> String {
    client_present::absolute(at, UtcOffset::UTC)
}

fn at(text: &str) -> Timestamp {
    text.parse().unwrap()
}

#[test]
fn near_times_are_relative() {
    let now = at("2026-11-30T21:00:00.000Z");
    assert_eq!(
        when(at("2026-11-30T21:00:20.000Z"), now),
        "in under a minute"
    );
    assert_eq!(when(at("2026-11-30T20:59:50.000Z"), now), "just now");
    assert_eq!(when(at("2026-11-30T21:14:30.000Z"), now), "in 14 minutes");
    assert_eq!(when(at("2026-11-30T20:55:00.000Z"), now), "5 minutes ago");
    assert_eq!(when(at("2026-11-30T23:10:00.000Z"), now), "in 2 hours");
}

#[test]
fn far_times_are_a_date_and_never_raw_iso() {
    let now = at("2026-12-05T10:00:00.000Z");
    let text = when(at("2026-11-30T21:04:11.000Z"), now);
    assert_eq!(text, "Nov 30, 2026, 21:04 UTC");
    assert!(!text.contains('T') || text.contains("UTC"));
    assert_eq!(
        absolute(at("2026-03-01T00:05:00.000Z")),
        "Mar 1, 2026, 00:05 UTC"
    );
    assert_eq!(
        absolute(at("2024-02-29T12:00:00.000Z")),
        "Feb 29, 2024, 12:00 UTC"
    );
}

#[test]
fn expiry_reads_as_a_deadline() {
    let now = at("2026-11-30T21:00:00.000Z");
    assert_eq!(
        expires(at("2026-11-30T21:14:30.000Z"), now),
        "Expires in 14 minutes"
    );
    assert_eq!(expires(at("2026-11-30T20:00:00.000Z"), now), "Expired");
}

#[test]
fn the_local_master_reads_naturally() {
    assert_eq!(master_place("This computer"), "this computer");
    assert_eq!(master_place(" this computer "), "this computer");
    assert_eq!(master_place("Home server"), "Home server");
    assert_eq!(
        master_subject("This computer"),
        "The master on this computer"
    );
    assert_eq!(master_subject("Home"), "Home");
    let sentence = format!("stored on {}", master_place("This computer"));
    assert_eq!(sentence, "stored on this computer");
}
