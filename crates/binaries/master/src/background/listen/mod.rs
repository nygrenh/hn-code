//! The background master's listener address: a persisted free loopback port.
use crate::prelude::*;

use std::{
    io::ErrorKind as IoKind,
    net::{Ipv4Addr, SocketAddr, TcpListener},
    path::Path,
};

use crate::config::{CONFIG_FILE, Settings};

/// The address the background master listens on. Without an explicit address a free
/// loopback port is picked and written to `master.toml`, so later starts reuse it.
/// The flag says the port is new, not configured. Blocking.
///
/// # Errors
///
/// `Config` naming the port when it is taken, `DataDir` when `master.toml` cannot be
/// written.
pub(super) fn choose(settings: &Settings) -> Result<(SocketAddr, bool), Error> {
    let config = settings.data_dir().join(CONFIG_FILE);
    if settings.listen_explicit() {
        let address = settings.listen();
        if address.port() != 0 {
            check_free(address, &config)?;
        }
        return Ok((address, false));
    }
    let address = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|probe| probe.local_addr())
        .map_err(|error| master_err!(Endpoint, "no free local port is available", error))?;
    persist(&config, address)?;
    Ok((address, true))
}

fn check_free(address: SocketAddr, config: &Path) -> Result<(), Error> {
    match TcpListener::bind(address) {
        Ok(_probe) => Ok(()),
        Err(error) if error.kind() == IoKind::AddrInUse => Err(master_err!(
            Config,
            format!(
                "port {} is already in use by another program; stop it, or set `listen` \
                 in {} to a free port",
                address.port(),
                config.display()
            ),
            error
        )),
        Err(error) => Err(master_err!(
            Config,
            format!(
                "cannot listen on {address}; change `listen` in {}",
                config.display()
            ),
            error
        )),
    }
}

fn persist(config: &Path, address: SocketAddr) -> Result<(), Error> {
    let existing = match std::fs::read_to_string(config) {
        Ok(text) => text,
        Err(error) if error.kind() == IoKind::NotFound => String::new(),
        Err(error) => return Err(master_err!(DataDir, "master.toml cannot be read", error)),
    };
    // Replace the line a previous attempt wrote; a top-level key must precede any table.
    let rest = match existing.split_once('\n') {
        Some((first, rest)) if first.starts_with("listen = \"") => rest,
        _ => existing.as_str(),
    };
    let text = format!("listen = \"{address}\"\n{rest}");
    let staged = config.with_extension("toml.tmp");
    std::fs::write(&staged, text)
        .and_then(|()| std::fs::rename(&staged, config))
        .map_err(|error| master_err!(DataDir, "master.toml cannot be written", error))
}
