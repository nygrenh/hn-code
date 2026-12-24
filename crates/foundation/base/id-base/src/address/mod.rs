//! The address of a model server: the origin of a base URL.
use crate::prelude::*;

use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    str::FromStr,
};

/// Name endings reserved for private networks.
const PRIVATE_SUFFIXES: [&str; 5] = [".localhost", ".local", ".lan", ".internal", ".home.arpa"];
const LOCALHOST: &str = "localhost";
/// Longest host name in DNS.
const MAX_HOST_BYTES: usize = 253;

/// Which server a base URL reaches, as `scheme://host[:port]`.
///
/// Two base URLs of one server give equal addresses: case, the usual port, a trailing dot,
/// the path and the name of the own machine do not matter. It never holds user info.
#[derive(Clone, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ServerAddress(String);

impl ServerAddress {
    /// Longest address in bytes.
    pub const MAX_BYTES: usize = "https://".len() + MAX_HOST_BYTES + ":65535".len();

    /// Returns the address of the server that `url` reaches. No name is resolved.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidFormat`] when `url` is no `http` or `https` URL with a host.
    pub fn of_url(url: &str) -> Result<Self, Error> {
        let (scheme, rest) = url
            .split_once("://")
            .ok_or_else(|| invalid("scheme is missing"))?;
        let scheme = scheme.to_ascii_lowercase();
        let usual_port = match scheme.as_str() {
            "http" => 80,
            "https" => 443,
            _ => return Err(invalid("scheme is not http or https")),
        };
        let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or_default();
        let host_port = authority
            .rsplit_once('@')
            .map_or(authority, |(_user, host)| host);
        let (host, port) = split_port(host_port)?;
        let host = host_name(host)?;
        let port = match port {
            None | Some("") => usual_port,
            Some(port) => port
                .parse::<u16>()
                .ok()
                .filter(|parsed| *parsed > 0 && port.bytes().all(|byte| byte.is_ascii_digit()))
                .ok_or_else(|| invalid("port is not a number from 1 to 65535"))?,
        };
        Ok(Self(if port == usual_port {
            format!("{scheme}://{host}")
        } else {
            format!("{scheme}://{host}:{port}")
        }))
    }

    /// Returns the address as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether the server is on the own machine or network: a private address, a bare host
    /// name or a private-network name.
    pub fn is_private(&self) -> bool {
        let host_port = self.0.split_once("://").map_or("", |(_scheme, rest)| rest);
        let Ok((host, _port)) = split_port(host_port) else {
            return false;
        };
        match host.parse::<IpAddr>() {
            Ok(IpAddr::V4(address)) => is_private_v4(address),
            Ok(IpAddr::V6(address)) => is_private_v6(address),
            Err(_not_an_address) => {
                !host.contains('.') || PRIVATE_SUFFIXES.iter().any(|end| host.ends_with(end))
            }
        }
    }
}

impl AsRef<str> for ServerAddress {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ServerAddress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl fmt::Debug for ServerAddress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "ServerAddress({self})")
    }
}

impl FromStr for ServerAddress {
    type Err = Error;

    /// Parses the text of an address, the only accepted form; see [`Self::of_url`] for URLs.
    fn from_str(text: &str) -> Result<Self, Error> {
        let address = Self::of_url(text)?;
        if address.0 == text {
            Ok(address)
        } else {
            Err(invalid("server address is not in its normal form"))
        }
    }
}

impl serde::Serialize for ServerAddress {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> serde::Deserialize<'de> for ServerAddress {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = <String as serde::Deserialize>::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// Splits `host[:port]`; the brackets of an IPv6 address are dropped.
fn split_port(host_port: &str) -> Result<(&str, Option<&str>), Error> {
    let Some(bracketed) = host_port.strip_prefix('[') else {
        return Ok(match host_port.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (host_port, None),
        });
    };
    let (host, rest) = bracketed
        .split_once(']')
        .ok_or_else(|| invalid("ipv6 address is not closed"))?;
    match rest.strip_prefix(':') {
        Some(port) => Ok((host, Some(port))),
        None if rest.is_empty() => Ok((host, None)),
        None => Err(invalid("text follows the ipv6 address")),
    }
}

/// Normalises a host without its brackets; an IPv6 address gets them back.
fn host_name(host: &str) -> Result<String, Error> {
    match host.parse::<IpAddr>() {
        Ok(address) if address.is_unspecified() => return Ok(LOCALHOST.to_owned()),
        Ok(IpAddr::V4(Ipv4Addr::LOCALHOST) | IpAddr::V6(Ipv6Addr::LOCALHOST)) => {
            return Ok(LOCALHOST.to_owned());
        }
        Ok(IpAddr::V4(address)) => return Ok(address.to_string()),
        Ok(IpAddr::V6(address)) => return Ok(format!("[{address}]")),
        Err(_not_an_address) => {}
    }
    let host = host.strip_suffix('.').unwrap_or(host).to_lowercase();
    let allowed = |ch: char| ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.');
    if host.is_empty() || host.len() > MAX_HOST_BYTES || !host.chars().all(allowed) {
        return Err(invalid("host is missing or not a host name"));
    }
    Ok(host)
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

fn invalid(message: &'static str) -> Error {
    id_err!(InvalidFormat, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_server_has_one_address() {
        for (url, expected) in [
            ("http://localhost:8080/v1", "http://localhost:8080"),
            ("http://127.0.0.1:8080", "http://localhost:8080"),
            ("http://[::1]:8080/", "http://localhost:8080"),
            ("http://0.0.0.0:8080", "http://localhost:8080"),
            (
                "HTTPS://API.Example.com.:443/v1?x=1",
                "https://api.example.com",
            ),
            ("http://gpubox:80", "http://gpubox"),
            ("http://gpubox:", "http://gpubox"),
            ("http://user:pass@gpubox:81/v1", "http://gpubox:81"),
            ("http://[FD00::5]:8000/v1", "http://[fd00::5]:8000"),
        ] {
            let address = ServerAddress::of_url(url).unwrap();
            assert_eq!(address.as_str(), expected, "{url}");
            assert_eq!(expected.parse::<ServerAddress>().unwrap(), address);
        }
    }

    #[test]
    fn text_that_names_no_server_is_refused() {
        for url in [
            "",
            "gpubox:8080",
            "ftp://gpubox",
            "http://",
            "http:///v1",
            "http://:8080",
            "http://a b",
            "http://gpubox:0",
            "http://gpubox:+80",
            "http://gpubox:99999",
            "http://[::1",
            "http://[::1]x",
            "http://a:b:c",
        ] {
            let error = ServerAddress::of_url(url).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidFormat, "{url}");
        }
        "http://gpubox/v1".parse::<ServerAddress>().unwrap_err();
        serde_json::from_str::<ServerAddress>("\"http://GPUBOX\"").unwrap_err();
        let long = format!("http://{}", "x".repeat(MAX_HOST_BYTES + 1));
        ServerAddress::of_url(&long).unwrap_err();
    }

    #[test]
    fn only_own_addresses_and_names_are_private() {
        for (url, expected) in [
            ("http://127.0.0.1:30000/v1", true),
            ("http://127.0.0.2:30000/v1", true),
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
            let address = ServerAddress::of_url(url).unwrap();
            assert_eq!(address.is_private(), expected, "{url}");
        }
    }
}
