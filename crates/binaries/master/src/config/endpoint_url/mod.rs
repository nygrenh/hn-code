//! Structural checks of advertised `ws://` and `wss://` endpoints.
use crate::prelude::*;

use std::net::Ipv6Addr;

/// Most advertised endpoints, as the invite format allows.
const MAX_ENDPOINTS: usize = 8;
/// Longest advertised endpoint.
const MAX_ENDPOINT_BYTES: usize = 256;

pub(super) fn check_endpoints(endpoints: &[String]) -> Result<(), Error> {
    if endpoints.len() > MAX_ENDPOINTS {
        return Err(master_err!(Config, "too many endpoints are configured"));
    }
    for endpoint in endpoints {
        if endpoint.len() > MAX_ENDPOINT_BYTES || !is_endpoint_url(endpoint) {
            return Err(master_err!(
                Config,
                "an endpoint is not a valid ws:// or wss:// url or is too long"
            ));
        }
    }
    Ok(())
}

/// Checks the URL structure without resolving the host or connecting to it.
fn is_endpoint_url(endpoint: &str) -> bool {
    let Some(rest) = endpoint
        .strip_prefix("ws://")
        .or_else(|| endpoint.strip_prefix("wss://"))
    else {
        return false;
    };
    if rest.is_empty() || !valid_percent_encoding(endpoint) {
        return false;
    }
    let (authority, suffix) = match rest.find(['/', '?', '#']) {
        Some(index) => match (rest.get(..index), rest.get(index..)) {
            (Some(authority), Some(suffix)) => (authority, suffix),
            _ => return false,
        },
        None => (rest, ""),
    };
    if authority.is_empty()
        || authority.contains('@')
        || suffix.chars().any(|character| {
            character.is_control() || character.is_whitespace() || character == '\\'
        })
    {
        return false;
    }

    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let Some(close) = bracketed.find(']') else {
            return false;
        };
        let (host, remainder) = match (bracketed.get(..close), bracketed.get(close + 1..)) {
            (Some(host), Some(remainder)) => (host, remainder),
            _ => return false,
        };
        if host.parse::<Ipv6Addr>().is_err() {
            return false;
        }
        let port = match remainder {
            "" => None,
            remainder => remainder.strip_prefix(':'),
        };
        if !remainder.is_empty() && !remainder.starts_with(':') {
            return false;
        }
        (host, port)
    } else {
        let mut parts = authority.split(':');
        let host = parts.next().unwrap_or_default();
        let port = parts.next();
        if parts.next().is_some() {
            return false;
        }
        (host, port)
    };
    if host.is_empty()
        || host.chars().any(|character| {
            character.is_control()
                || character.is_whitespace()
                || matches!(character, '[' | ']' | '\\' | '%')
        })
    {
        return false;
    }
    match port {
        None => true,
        Some(port) => !port.is_empty() && port.parse::<u16>().is_ok(),
    }
}

fn valid_percent_encoding(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.iter().enumerate().all(|(index, byte)| {
        *byte != b'%'
            || bytes.get(index + 1).is_some_and(u8::is_ascii_hexdigit)
                && bytes.get(index + 2).is_some_and(u8::is_ascii_hexdigit)
    })
}
