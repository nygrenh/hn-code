#![expect(
    unused_imports,
    reason = "convention prelude import; endpoint tests need no prelude items"
)]
use crate::prelude::*;

use super::LocalModelsEndpoint;

#[test]
fn endpoint_rejects_domains_and_non_loopback_addresses_without_resolution() {
    assert!(LocalModelsEndpoint::parse("http://localhost:3000/v1").is_none());
    assert!(LocalModelsEndpoint::parse("https://api.example.test/v1").is_none());
    assert!(LocalModelsEndpoint::parse("http://192.0.2.1:3000/v1").is_none());
}

#[test]
fn endpoint_accepts_ipv4_and_bracketed_ipv6_loopback_literals() {
    assert!(LocalModelsEndpoint::parse("http://127.0.0.1:3000/v1").is_some());
    assert!(LocalModelsEndpoint::parse("http://[::1]:3000/v1").is_some());
}
