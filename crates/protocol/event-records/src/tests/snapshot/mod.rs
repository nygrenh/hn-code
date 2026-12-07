//! Checked-in encoded-body snapshots; `HN_CODE_UPDATE_SNAPSHOTS=1` rewrites them.
#![expect(
    clippy::indexing_slicing,
    reason = "slices are bounded by the loop index and the unit length"
)]
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

/// Set to `1` to rewrite snapshot files instead of comparing them.
pub(super) const UPDATE_ENV: &str = "HN_CODE_UPDATE_SNAPSHOTS";

/// A unit repeated at least this many times is collapsed.
const MIN_RUN: usize = 4;

/// Longest repeated unit, in bytes, that is collapsed (e.g. `20 61*32`).
const MAX_UNIT: usize = 512;

/// Hex with repeated units collapsed: `0102 ff*32 (20 61*32)*4 00`.
pub(super) fn rle_hex(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut literal = String::new();
    let mut index = 0;
    while index < bytes.len() {
        let rest = &bytes[index..];
        match longest_run(rest) {
            Some((unit, count)) => {
                flush(&mut out, &mut literal);
                let token = if unit == 1 {
                    format!("{}*{count}", hex(&rest[..1]))
                } else {
                    format!("({})*{count}", rle_hex(&rest[..unit]))
                };
                push_token(&mut out, &token);
                index += unit * count;
            }
            None => {
                literal.push_str(&hex(&rest[..1]));
                index += 1;
            }
        }
    }
    flush(&mut out, &mut literal);
    if out.is_empty() {
        out.push_str("empty");
    }
    out
}

/// The `(unit length, repeat count)` covering the most bytes at the start of `bytes`.
fn longest_run(bytes: &[u8]) -> Option<(usize, usize)> {
    (1..=MAX_UNIT.min(bytes.len()))
        .map(|unit| {
            let head = &bytes[..unit];
            let count = bytes
                .chunks_exact(unit)
                .take_while(|chunk| *chunk == head)
                .count();
            (unit, count)
        })
        .filter(|&(_, count)| count >= MIN_RUN)
        .max_by_key(|&(unit, count)| (unit * count, std::cmp::Reverse(unit)))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, byte| {
        write!(out, "{byte:02x}").expect("writes to a string");
        out
    })
}

fn flush(out: &mut String, literal: &mut String) {
    if !literal.is_empty() {
        push_token(out, literal);
        literal.clear();
    }
}

fn push_token(out: &mut String, token: &str) {
    if !out.is_empty() {
        out.push(' ');
    }
    out.push_str(token);
}

/// Compares `entries` (key → value) with the snapshot at `path`.
///
/// Keys are single-line, space-separated `<code> <name> <variant…>` and must
/// not contain ` = `. Fails listing every changed, missing and stale key.
pub(super) fn check(path: &Path, header: &str, entries: &[(String, String)]) {
    let mut current = BTreeMap::new();
    for (key, value) in entries {
        assert!(!key.contains(" = "), "snapshot key {key:?} contains ` = `");
        assert!(
            current.insert(key.clone(), value.clone()).is_none(),
            "duplicate snapshot key {key}"
        );
    }
    if std::env::var(UPDATE_ENV).as_deref() == Ok("1") {
        let mut text = String::new();
        for line in header.lines() {
            writeln!(text, "# {line}").expect("writes to a string");
        }
        for (key, value) in &current {
            writeln!(text, "{key} = {value}").expect("writes to a string");
        }
        std::fs::write(path, text).expect("snapshot file is writable");
        return;
    }
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut stored = BTreeMap::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let (key, value) = line
            .split_once(" = ")
            .unwrap_or_else(|| panic!("malformed snapshot line {line:?}"));
        stored.insert(key.to_owned(), value.to_owned());
    }
    let mut problems = Vec::new();
    for (key, value) in &current {
        match stored.get(key) {
            None => problems.push(format!("no snapshot: {key}")),
            Some(old) if old != value => problems.push(format!("changed: {key}")),
            Some(_) => {}
        }
    }
    for key in stored.keys().filter(|key| !current.contains_key(*key)) {
        problems.push(format!("snapshot without a kind: {key}"));
    }
    assert!(
        problems.is_empty(),
        "{} does not match the encoded bodies; if the change is deliberate, rerun with \
         {UPDATE_ENV}=1 and commit the snapshot:\n{}",
        path.display(),
        problems.join("\n")
    );
}
