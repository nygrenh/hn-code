//! The background master's listener address: a persisted free loopback port.
use crate::prelude::*;

use std::{
    io::ErrorKind as IoKind,
    net::{Ipv4Addr, SocketAddr, TcpListener},
    path::Path,
};

use crate::config::{CONFIG_FILE, Settings};

/// Below every platform's ephemeral range, so nothing is handed the port while the master is down.
const PORTS: std::ops::Range<u16> = 10_000..32_768;
/// Random ports probed before giving up.
const PICK_ATTEMPTS: u32 = 64;

/// The address the background master listens on. Without an explicit address a free
/// loopback port from [`PORTS`] is picked and written to `master.toml`, so later starts reuse it.
/// The flag says the port is new, not configured. Blocking.
///
/// # Errors
///
/// `Config` naming the port when it is taken, `DataDir` when `master.toml` cannot be
/// written, `Runtime` without entropy, `Endpoint` when no probed port is free.
pub(super) fn choose(settings: &Settings) -> Result<(SocketAddr, bool), Error> {
    let config = settings.data_dir().join(CONFIG_FILE);
    if settings.listen_explicit() {
        let address = settings.listen();
        if address.port() != 0 {
            check_free(address, &config)?;
        }
        return Ok((address, false));
    }
    let address = pick_free()?;
    persist(&config, address)?;
    Ok((address, true))
}

fn pick_free() -> Result<SocketAddr, Error> {
    let span = u32::from(PORTS.end - PORTS.start);
    let mut last = None;
    for _ in 0..PICK_ATTEMPTS {
        let random = getrandom::u32()
            .map_err(|error| master_err!(Runtime, "no entropy to pick a port", error))?;
        // The remainder is below `span`, so it fits.
        let port = PORTS.start + (random % span) as u16;
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        match TcpListener::bind(address) {
            Ok(_probe) => return Ok(address),
            Err(error) => last = Some(error),
        }
    }
    Err(match last {
        Some(error) => master_err!(Endpoint, "no free local port is available", error),
        None => master_err!(Endpoint, "no free local port is available"),
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_loopback_port_below_the_ephemeral_range() {
        for _ in 0..16 {
            let address = pick_free().unwrap();
            assert!(address.ip().is_loopback());
            assert!(PORTS.contains(&address.port()), "{address}");
        }
    }
}
