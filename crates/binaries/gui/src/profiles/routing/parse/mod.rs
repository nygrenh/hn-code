//! Field parsing of the routing section.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::HashSet;

use client_state::view::{CostView, Quantization};

use super::parse_per_mtok;

/// Comma-separated entries, trimmed, blanks dropped.
pub(super) fn list(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(super) fn joined(items: &[String]) -> String {
    items.join(", ")
}

/// A provider slug list: unique `[a-z0-9._/-]` entries.
pub(super) fn slugs(text: &str, why: &'static str) -> Result<Vec<String>, &'static str> {
    let items = list(text);
    let valid = |s: &String| {
        s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._/-".contains(&b))
    };
    let unique = items.iter().collect::<HashSet<_>>().len() == items.len();
    (unique && items.iter().all(valid))
        .then_some(items)
        .ok_or(why)
}

pub(super) fn quantization(name: &str) -> Option<Quantization> {
    (1..=9).map(Quantization::from_code).find(|q| {
        client_present::quantization(*q)
            .headline
            .eq_ignore_ascii_case(name)
    })
}

pub(super) fn positive(text: &str, why: &'static str) -> Result<Option<u32>, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    text.parse::<u32>()
        .ok()
        .filter(|n| *n > 0)
        .map(Some)
        .ok_or(why)
}

pub(super) fn price(text: &str, why: &'static str) -> Result<Option<CostView>, &'static str> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    parse_per_mtok(text).map(Some).ok_or(why)
}
