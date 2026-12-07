//! The name this device pairs under by default.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::connection::invite::default_device_name;

#[cfg(target_os = "linux")]
#[test]
fn the_default_device_name_is_the_host_name_not_the_program() {
    let real = std::fs::read_to_string("/proc/sys/kernel/hostname").expect("kernel host name");
    let real = real.trim();
    assert!(!real.is_empty(), "the test machine has a host name");
    assert_eq!(default_device_name(), real);
    assert_ne!(default_device_name(), "hn-code-gui");
}

#[test]
fn the_default_device_name_is_a_valid_name() {
    let name = default_device_name();
    assert!(!name.is_empty());
    assert!(name.len() <= client_state::view::MAX_INVITE_LABEL);
    assert_eq!(name.trim(), name);
}
