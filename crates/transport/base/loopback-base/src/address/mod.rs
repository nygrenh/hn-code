#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::{
    hash::{BuildHasher, RandomState},
    net::{Ipv4Addr, SocketAddr, TcpListener},
    ops::Range,
};

/// Below the default range of port-0 binds on Linux, macOS and Windows.
pub(crate) const PORTS: Range<u16> = 10_000..32_768;
/// Random ports probed before giving up.
const ATTEMPTS: u32 = 64;

/// A random loopback address that no port-0 bind is given, free when probed.
///
/// Only another caller picking the same port can take it. Returns `None` when every probed
/// port was taken. Blocks for a few local system calls.
#[must_use]
pub fn free_address() -> Option<SocketAddr> {
    let span = u64::from(PORTS.end - PORTS.start);
    (0..ATTEMPTS).find_map(|attempt| {
        // Each `RandomState` has its own keys, so the hash is random.
        let offset = RandomState::new().hash_one(attempt) % span;
        let port = PORTS.start + u16::try_from(offset).ok()?;
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        TcpListener::bind(address).ok().map(|_probe| address)
    })
}
