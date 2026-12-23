//! Tells a server on the user's own machine or network from a hosted service.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent_http_base::reqwest::Url;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Name endings reserved for private networks.
const PRIVATE_SUFFIXES: [&str; 5] = [".localhost", ".local", ".lan", ".internal", ".home.arpa"];

/// Whether `url` names a private address, a bare host name or a private-network name.
/// No name is resolved.
pub(crate) fn is_self_hosted(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let literal = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    match literal.parse::<IpAddr>() {
        Ok(IpAddr::V4(address)) => is_private_v4(address),
        Ok(IpAddr::V6(address)) => is_private_v6(address),
        Err(_not_an_address) => {
            let host = host.trim_end_matches('.').to_ascii_lowercase();
            !host.contains('.') || PRIVATE_SUFFIXES.iter().any(|end| host.ends_with(end))
        }
    }
}

fn is_private_v4(address: Ipv4Addr) -> bool {
    let [first, second, ..] = address.octets();
    // 100.64.0.0/10 is shared address space, which private overlay networks use.
    let shared = first == 100 && (64..128).contains(&second);
    address.is_loopback() || address.is_private() || address.is_link_local() || shared
}

fn is_private_v6(address: Ipv6Addr) -> bool {
    match address.to_ipv4_mapped() {
        Some(mapped) => is_private_v4(mapped),
        None => {
            address.is_loopback() || address.is_unique_local() || address.is_unicast_link_local()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_private_addresses_and_names_are_self_hosted() {
        for (url, expected) in [
            ("http://127.0.0.1:30000/v1", true),
            ("http://[::1]:8080", true),
            ("http://localhost:1234", true),
            ("http://192.168.1.20:8000", true),
            ("http://100.101.1.2:8000", true),
            ("http://[fd00::5]:8000", true),
            ("http://gpubox:8000", true),
            ("http://gpubox.lan", true),
            ("https://api.openai.com", false),
            ("https://api.example.com/v1", false),
            ("http://8.8.8.8", false),
            ("http://100.128.0.1", false),
            ("http://[2001:4860:4860::8888]", false),
            ("https://notlocal.example", false),
        ] {
            let url = Url::parse(url).unwrap();
            assert_eq!(is_self_hosted(&url), expected, "{url}");
        }
    }
}
