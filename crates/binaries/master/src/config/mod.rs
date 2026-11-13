//! Master settings: flags and `TAU_*` variables win over `master.toml` in the data
//! directory, which wins over the defaults.
use crate::prelude::*;

use std::{
    ffi::OsString,
    io::Read,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
};

use catalog::MasterDisplayName;
use serde::Deserialize;

/// The optional config file inside the data directory.
pub(crate) const CONFIG_FILE: &str = "master.toml";
/// Listener address when none is configured.
pub(crate) const DEFAULT_LISTEN: &str = "127.0.0.1:4321";
/// Display name when none is configured.
pub(crate) const DEFAULT_NAME: &str = "tau master";
/// Largest config file read.
const MAX_CONFIG_BYTES: u64 = 64 * 1024;
/// Most advertised endpoints, as the invite format allows.
const MAX_ENDPOINTS: usize = 8;
/// Longest advertised endpoint.
const MAX_ENDPOINT_BYTES: usize = 256;

/// Values given as flags or environment variables.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Overrides {
    pub(crate) data_dir: Option<PathBuf>,
    pub(crate) listen: Option<String>,
    pub(crate) endpoints: Vec<String>,
    pub(crate) name: Option<String>,
}

/// `master.toml`. Unknown keys are rejected so typos do not pass silently.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct FileConfig {
    pub(crate) listen: Option<String>,
    pub(crate) endpoints: Option<Vec<String>>,
    pub(crate) name: Option<String>,
}

impl FileConfig {
    /// Parses the file text.
    ///
    /// # Errors
    ///
    /// `Config` for invalid TOML, a wrong type or an unknown key.
    pub(crate) fn parse(text: &str) -> Result<Self, Error> {
        toml::from_str(text)
            .map_err(|error| master_err!(Config, format!("{CONFIG_FILE} is invalid"), error))
    }
}

/// Resolved settings of one invocation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Settings {
    data_dir: PathBuf,
    listen: SocketAddr,
    endpoints: Vec<String>,
    name: MasterDisplayName,
}

impl Settings {
    /// Resolves the data directory, reads its `master.toml` when present and merges.
    /// Blocking: reads the config file.
    ///
    /// # Errors
    ///
    /// `Config` when no data directory can be found, the file is unreadable or invalid,
    /// or a merged value is invalid.
    pub(crate) fn load(
        overrides: Overrides,
        env: &dyn Fn(&str) -> Option<OsString>,
    ) -> Result<Self, Error> {
        let data_dir = match &overrides.data_dir {
            Some(dir) => dir.clone(),
            None => default_data_dir(env).ok_or_else(|| {
                master_err!(Config, "no data directory: set TAU_DATA_DIR or --data-dir")
            })?,
        };
        let data_dir = std::path::absolute(&data_dir)
            .map_err(|error| master_err!(Config, "data directory path is invalid", error))?;
        let file = read_file(&data_dir.join(CONFIG_FILE))?;
        Self::resolve(data_dir, overrides, file.unwrap_or_default())
    }

    /// Merges flags over the file over the defaults and validates the result.
    ///
    /// # Errors
    ///
    /// `Config` naming the invalid value.
    pub(crate) fn resolve(
        data_dir: PathBuf,
        overrides: Overrides,
        file: FileConfig,
    ) -> Result<Self, Error> {
        let listen = overrides
            .listen
            .or(file.listen)
            .unwrap_or_else(|| DEFAULT_LISTEN.to_owned());
        let listen: SocketAddr = listen
            .parse()
            .map_err(|error| master_err!(Config, "listen address is not `ip:port`", error))?;
        let endpoints = if overrides.endpoints.is_empty() {
            file.endpoints.unwrap_or_default()
        } else {
            overrides.endpoints
        };
        check_endpoints(&endpoints)?;
        let name = overrides
            .name
            .or(file.name)
            .unwrap_or_else(|| DEFAULT_NAME.to_owned());
        let name = MasterDisplayName::try_from(name.as_str())
            .map_err(|error| master_err!(Config, "master name is invalid", error))?;
        Ok(Self {
            data_dir,
            listen,
            endpoints,
            name,
        })
    }

    /// The absolute data directory.
    pub(crate) fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// The listener address.
    pub(crate) const fn listen(&self) -> SocketAddr {
        self.listen
    }

    /// The display name.
    pub(crate) const fn name(&self) -> &MasterDisplayName {
        &self.name
    }

    /// The endpoints put into invites: the configured ones, else `ws://` at `bound`
    /// with an unspecified address replaced by loopback.
    ///
    /// # Errors
    ///
    /// `Config` when none is configured and `bound` has port 0.
    pub(crate) fn advertised(&self, bound: SocketAddr) -> Result<Vec<String>, Error> {
        if !self.endpoints.is_empty() {
            return Ok(self.endpoints.clone());
        }
        if bound.port() == 0 {
            return Err(master_err!(
                Config,
                "no endpoint to advertise: set --endpoint or a fixed listen port"
            ));
        }
        let ip = match bound.ip() {
            IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
            ip => ip,
        };
        Ok(vec![format!("ws://{}", SocketAddr::new(ip, bound.port()))])
    }
}

fn check_endpoints(endpoints: &[String]) -> Result<(), Error> {
    if endpoints.len() > MAX_ENDPOINTS {
        return Err(master_err!(Config, "too many endpoints are configured"));
    }
    for endpoint in endpoints {
        let host = endpoint
            .strip_prefix("ws://")
            .or_else(|| endpoint.strip_prefix("wss://"));
        if endpoint.len() > MAX_ENDPOINT_BYTES || host.is_none_or(str::is_empty) {
            return Err(master_err!(
                Config,
                "an endpoint is not a ws:// or wss:// url or is too long"
            ));
        }
    }
    Ok(())
}

/// `$XDG_DATA_HOME/tau/master`, else `~/.local/share/tau/master`.
fn default_data_dir(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let from = |name: &str| {
        env(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    from("XDG_DATA_HOME")
        .map(|dir| dir.join("tau").join("master"))
        .or_else(|| from("HOME").map(|home| home.join(".local/share/tau/master")))
}

fn read_file(path: &Path) -> Result<Option<FileConfig>, Error> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(master_err!(
                Config,
                format!("{CONFIG_FILE} cannot be read"),
                error
            ));
        }
    };
    let mut text = String::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|error| master_err!(Config, format!("{CONFIG_FILE} cannot be read"), error))?;
    if u64::try_from(text.len()).is_ok_and(|len| len > MAX_CONFIG_BYTES) {
        return Err(master_err!(Config, format!("{CONFIG_FILE} is too large")));
    }
    FileConfig::parse(&text).map(Some)
}
