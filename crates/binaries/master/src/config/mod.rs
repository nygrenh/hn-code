//! Master settings: flags and `TAU_*` variables win over `master.toml` in the data
//! directory, which wins over the defaults.
use crate::prelude::*;

use std::{
    ffi::OsString,
    io::Read,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
};

use catalog::{KeyStoreBackend, MasterDisplayName, ProviderKind};
use master_endpoint::{EndpointConfig, EndpointConfigParts};
use master_runtime::{RuntimeConfig, RuntimeConfigParts};
use serde::Deserialize;

pub(crate) use tuning::{EndpointSection, RuntimeSection};

mod endpoint_url;
mod tuning;

/// The optional config file inside the data directory.
pub(crate) const CONFIG_FILE: &str = "master.toml";
/// Listener address when none is configured.
pub(crate) const DEFAULT_LISTEN: &str = "127.0.0.1:4321";
/// Display name when none is configured.
pub(crate) const DEFAULT_NAME: &str = "tau master";
/// Largest config file read.
const MAX_CONFIG_BYTES: u64 = 64 * 1024;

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
    /// Runtime bounds and deadlines over the compiled defaults.
    #[serde(default)]
    pub(crate) runtime: RuntimeSection,
    /// Endpoint bounds and deadlines over the compiled defaults.
    #[serde(default)]
    pub(crate) endpoint: EndpointSection,
}

impl FileConfig {
    /// Parses the file text.
    ///
    /// # Errors
    ///
    /// `Config` for invalid TOML, a wrong type or an unknown key, naming it.
    pub(crate) fn parse(text: &str) -> Result<Self, Error> {
        toml::from_str(text).map_err(|error| {
            let reason = error.message().trim().to_owned();
            master_err!(Config, format!("{CONFIG_FILE} is invalid: {reason}"), error)
        })
    }
}

/// Resolved settings of one invocation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Settings {
    data_dir: PathBuf,
    listen: SocketAddr,
    listen_explicit: bool,
    endpoints: Vec<String>,
    name: MasterDisplayName,
    runtime: RuntimeConfig,
    /// Validated with no endpoints; the served ones are set after the bind.
    endpoint: EndpointConfigParts,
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
        let data_dir = resolve_data_dir(overrides.data_dir.clone(), env)?;
        let file = read_file(&data_dir.join(CONFIG_FILE))?;
        Self::resolve(data_dir, overrides, file.unwrap_or_default())
    }

    /// Merges flags over the file over the defaults and validates the result, including
    /// the `[runtime]` and `[endpoint]` bounds.
    ///
    /// # Errors
    ///
    /// `Config` naming the invalid value or `[table] key`.
    pub(crate) fn resolve(
        data_dir: PathBuf,
        overrides: Overrides,
        file: FileConfig,
    ) -> Result<Self, Error> {
        let listen_explicit = overrides.listen.is_some() || file.listen.is_some();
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
        endpoint_url::check_endpoints(&endpoints)?;
        let name = overrides
            .name
            .or(file.name)
            .unwrap_or_else(|| DEFAULT_NAME.to_owned());
        let name = MasterDisplayName::try_from(name.as_str())
            .map_err(|error| master_err!(Config, "master name is invalid", error))?;
        let mut runtime = RuntimeConfigParts::new(name.clone(), KeyStoreBackend::File);
        file.runtime.apply(&mut runtime)?;
        let runtime = RuntimeConfig::try_new(runtime).map_err(RuntimeSection::invalid)?;
        RuntimeSection::check_consistent(runtime.parts())?;
        let mut endpoint = EndpointConfigParts::new(name.as_str(), Vec::new());
        file.endpoint.apply(&mut endpoint)?;
        EndpointConfig::try_new(endpoint.clone()).map_err(EndpointSection::invalid)?;
        EndpointSection::check_consistent(&endpoint)?;
        Ok(Self {
            data_dir,
            listen,
            listen_explicit,
            endpoints,
            name,
            runtime,
            endpoint,
        })
    }

    /// The validated runtime configuration.
    pub(crate) const fn runtime(&self) -> &RuntimeConfig {
        &self.runtime
    }

    /// The endpoint configuration serving `endpoints` and `provider_kinds`.
    ///
    /// # Errors
    ///
    /// `Config` when the advertised endpoints or provider kinds are refused.
    pub(crate) fn endpoint(
        &self,
        endpoints: Vec<String>,
        provider_kinds: Vec<ProviderKind>,
    ) -> Result<EndpointConfig, Error> {
        let mut parts = self.endpoint.clone();
        parts.endpoints = endpoints;
        parts.provider_kinds = provider_kinds;
        EndpointConfig::try_new(parts).map_err(EndpointSection::invalid)
    }

    /// The absolute data directory.
    pub(crate) fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub(crate) fn background_listen(&self) -> SocketAddr {
        if self.listen_explicit {
            self.listen
        } else {
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
        }
    }

    pub(crate) fn advertised_for_background(&self) -> &[String] {
        &self.endpoints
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

/// Resolves only the directory path, without reading configuration or opening stores.
pub(crate) fn resolve_data_dir(
    explicit: Option<PathBuf>,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, Error> {
    let path = explicit
        .or_else(|| default_data_dir(env))
        .ok_or_else(|| master_err!(Config, "no data directory: set TAU_DATA_DIR or --data-dir"))?;
    std::path::absolute(path)
        .map_err(|error| master_err!(Config, "data directory path is invalid", error))
}

/// `$XDG_DATA_HOME/tau/master`, else `~/.local/share/tau/master`; on Windows
/// `%LOCALAPPDATA%/tau/master` first.
fn default_data_dir(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let from = |name: &str| {
        env(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let local = if cfg!(windows) {
        from("LOCALAPPDATA").map(|dir| dir.join("tau").join("master"))
    } else {
        None
    };
    local
        .or_else(|| from("XDG_DATA_HOME").map(|dir| dir.join("tau").join("master")))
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
