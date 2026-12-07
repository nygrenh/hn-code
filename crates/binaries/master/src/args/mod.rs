//! Command-line arguments and subcommand dispatch.
use crate::prelude::*;

use std::{
    ffi::OsString,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
    time::Duration,
};

use clap::{ArgAction, Args, Parser, Subcommand};

use crate::config::{Overrides, Settings};

/// The hn-code master.
#[derive(Debug, Parser)]
#[command(name = "hn-code-master", version, about, propagate_version = true)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Option<Command>,
    /// Delete master.db and its WAL/SHM sidecars, then exit. Loses registered devices,
    /// projects, profiles and the session index. Identity keys, master.toml and session
    /// files remain; retained sessions are no longer indexed and may be quarantined
    /// at next start. Refuses a running master's locked directory. Deletion can be
    /// partial on I/O failure; rerun to finish. Cannot be combined with subcommands.
    #[arg(long, conflicts_with_all = ["listen", "endpoints", "name"])]
    pub(crate) reset_db: bool,
    /// Data directory; created with mode 0700 when missing.
    #[arg(long, global = true, env = "HN_CODE_DATA_DIR")]
    pub(crate) data_dir: Option<PathBuf>,
    /// Address the WebSocket listener binds, `host:port`.
    #[arg(long, global = true, env = "HN_CODE_LISTEN")]
    pub(crate) listen: Option<String>,
    /// Endpoint advertised in invites (`ws://host:port`); repeat or comma-separate.
    #[arg(
        long = "endpoint",
        global = true,
        env = "HN_CODE_ENDPOINTS",
        value_delimiter = ','
    )]
    pub(crate) endpoints: Vec<String>,
    /// Display name, written at first start.
    #[arg(long, global = true, env = "HN_CODE_MASTER_NAME")]
    pub(crate) name: Option<String>,
    /// More log output on stderr (`HN_CODE_LOG` overrides it).
    #[arg(short, long, global = true, action = ArgAction::Count)]
    pub(crate) verbose: u8,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Run the master (the default).
    Serve,
    /// Start or reuse an independent master and print a pairing link.
    Background {
        /// Maximum readiness wait in milliseconds.
        #[arg(long, default_value = "30000")]
        timeout_ms: u64,
        /// Also print a single-use pairing link on stdout.
        #[arg(long)]
        invite: bool,
    },
    /// Show whether a master runs on the data directory.
    Status {
        /// Machine-readable `key=value` lines.
        #[arg(long)]
        porcelain: bool,
    },
    /// Ask the running master to shut down and wait for it.
    Stop {
        /// Maximum wait in milliseconds.
        #[arg(long, default_value = "15000")]
        timeout_ms: u64,
        /// Machine-readable `key=value` lines.
        #[arg(long)]
        porcelain: bool,
    },
    /// Print a single-use pairing link for `hn-code masters add`.
    Invite(InviteArgs),
    /// List or revoke paired devices.
    #[command(subcommand)]
    Devices(DevicesCommand),
}

#[derive(Debug, Subcommand)]
pub(crate) enum DevicesCommand {
    /// Print `id state kind name` per paired device.
    List,
    /// Revoke a device, the last one included, and close its connections.
    Revoke {
        /// The device id, as `devices list` prints it.
        device: String,
    },
}

#[derive(Debug, Args)]
pub(crate) struct InviteArgs {
    /// Label stored with the invite.
    #[arg(long, default_value = "")]
    pub(crate) label: String,
    /// Lifetime in seconds, 60 to 900.
    #[arg(long, default_value = "600", value_parser = seconds)]
    pub(crate) ttl: Duration,
}

impl Cli {
    /// The values given as flags or `HN_CODE_*` variables.
    pub(crate) fn overrides(&self) -> Overrides {
        Overrides {
            data_dir: self.data_dir.clone(),
            listen: self.listen.clone(),
            endpoints: self.endpoints.clone(),
            name: self.name.clone(),
        }
    }

    /// Resolves the settings from these flags, the environment and `master.toml`.
    /// Blocking: reads the config file.
    ///
    /// # Errors
    ///
    /// `Config` for an invalid value or config file.
    pub(crate) fn settings(&self) -> Result<Settings, Error> {
        Settings::load(self.overrides(), &|name| std::env::var_os(name))
    }
}

/// A parse that ended the process: help, version or a usage error.
#[derive(Debug)]
pub(crate) struct ParseExit(clap::Error);

impl ParseExit {
    /// Prints clap's message; 0 for help and version, else the usage exit code.
    pub(crate) fn report(&self) -> ExitCode {
        // Printing fails only when the stream is gone; the exit code still tells.
        match self.0.print() {
            Ok(()) | Err(_) => {}
        }
        if self.0.use_stderr() {
            ExitCode::from(crate::error::exit_code(&ErrorKind::Usage))
        } else {
            ExitCode::SUCCESS
        }
    }

    /// clap's error kind.
    #[cfg(test)]
    pub(crate) fn kind(&self) -> clap::error::ErrorKind {
        self.0.kind()
    }
}

/// Parses `args`, the first being the program name.
///
/// # Errors
///
/// [`ParseExit`] for `--help`, `--version` and invalid arguments.
pub(crate) fn parse<I, T>(args: I) -> Result<Cli, ParseExit>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let cli = Cli::try_parse_from(args).map_err(ParseExit)?;
    if cli.reset_db && cli.command.is_some() {
        let error = <Cli as clap::CommandFactory>::command().error(
            clap::error::ErrorKind::ArgumentConflict,
            "--reset-db cannot be combined with a subcommand",
        );
        return Err(ParseExit(error));
    }
    Ok(cli)
}

/// Runs the chosen subcommand.
///
/// # Errors
///
/// The subcommand's errors.
pub(crate) async fn run(command: Option<Command>, settings: Settings) -> Result<(), Error> {
    match command {
        None | Some(Command::Serve) => crate::serve::serve(settings).await,
        Some(Command::Background { timeout_ms, invite }) => {
            let started =
                crate::background::start(&settings, Duration::from_millis(timeout_ms), invite)
                    .await?;
            eprintln!("{}", started.summary(&settings));
            started.link.map_or(Ok(()), |link| write_invite(&link))
        }
        Some(Command::Status { porcelain }) => {
            write_output(&crate::control::status(&settings, porcelain).await?)
        }
        Some(Command::Stop {
            timeout_ms,
            porcelain,
        }) => {
            let timeout = Duration::from_millis(timeout_ms);
            write_output(&crate::control::stop(&settings, timeout, porcelain).await?)
        }
        Some(Command::Invite(args)) => {
            let link = crate::invite::invite(&settings, &args.label, args.ttl).await?;
            write_invite(&link)
        }
        Some(Command::Devices(DevicesCommand::List)) => {
            let listed = crate::devices::list(&settings).await?;
            write_output(&listed)
        }
        Some(Command::Devices(DevicesCommand::Revoke { device })) => {
            let line = match crate::devices::revoke(&settings, &device).await? {
                crate::devices::Revoked::Now => format!("revoked {device}\n"),
                crate::devices::Revoked::Already => format!("already revoked {device}\n"),
            };
            write_output(&line)
        }
    }
}

pub(crate) fn write_output(text: &str) -> Result<(), Error> {
    let mut output = io::stdout().lock();
    match output
        .write_all(text.as_bytes())
        .and_then(|()| output.flush())
    {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(master_err!(Runtime, "output cannot be written", error)),
    }
}

fn write_invite(link: &str) -> Result<(), Error> {
    write_invite_to(io::stdout().lock(), link)
}

pub(crate) fn write_invite_to(mut output: impl Write, link: &str) -> Result<(), Error> {
    let result = output
        .write_all(link.as_bytes())
        .and_then(|()| output.write_all(b"\n"))
        .and_then(|()| output.flush());
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(master_err!(
            Runtime,
            "invite output cannot be written",
            error
        )),
    }
}

fn seconds(text: &str) -> Result<Duration, String> {
    text.parse::<u64>()
        .map(Duration::from_secs)
        .map_err(|error| error.to_string())
}
