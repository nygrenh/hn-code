use crate::prelude::*;

use crate::address::PORTS;
use std::collections::HashSet;

#[test]
fn addresses_are_loopback_below_the_system_range_and_free() {
    let mut ports = HashSet::new();
    for _ in 0..16 {
        let address = free_address().unwrap();
        assert!(address.ip().is_loopback());
        assert!(PORTS.contains(&address.port()), "{address}");
        ports.insert(address.port());
    }
    assert!(ports.len() > 1, "always the same port: {ports:?}");
}
