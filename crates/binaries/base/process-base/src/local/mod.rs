//! Status and stop of the local master of one data directory.
use crate::prelude::*;

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use crate::exec;

/// Bound of `status`.
const STATUS_TIMEOUT: Duration = Duration::from_secs(15);
/// How long the master gets to drain on `stop`.
const STOP_TIMEOUT: Duration = Duration::from_secs(15);

/// A `hn-code-master` executable to control a local master with.
#[derive(Clone, Debug)]
pub struct LocalMaster {
    executable: PathBuf,
}

impl LocalMaster {
    /// The `hn-code-master` beside the current executable, else the one on `PATH`.
    pub fn locate() -> Self {
        let name = format!("hn-code-master{}", std::env::consts::EXE_SUFFIX);
        let beside = std::env::current_exe()
            .ok()
            .map(|path| path.with_file_name(&name))
            .filter(|path| path.is_file());
        Self {
            executable: beside.unwrap_or_else(|| PathBuf::from(name)),
        }
    }

    /// The master executable at `path`.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            executable: path.into(),
        }
    }

    pub(crate) fn executable(&self) -> &Path {
        &self.executable
    }

    /// Whether a master holds `data_dir`, and which.
    ///
    /// # Errors
    ///
    /// `Io` when the executable cannot run, `Timeout` when it stalls, `Control` when it
    /// fails or prints something unexpected. Nothing changes on error.
    ///
    /// # Panics
    ///
    /// Does not intentionally panic.
    pub fn status(&self, data_dir: &Path) -> Result<LocalMasterStatus, Error> {
        let mut command = Command::new(&self.executable);
        command
            .arg("--data-dir")
            .arg(data_dir)
            .args(["status", "--porcelain"]);
        let finished = exec::run(&mut command, STATUS_TIMEOUT)?;
        if !finished.status.success() {
            return Err(failure(&finished, "the master status could not be read"));
        }
        parse_status(&finished.stdout)
    }

    /// Asks the master of `data_dir` to shut down and waits until it has.
    ///
    /// # Errors
    ///
    /// `Io` when the executable cannot run, `Timeout` when the master does not stop
    /// within the bound, `Control` when it fails or prints something unexpected. A
    /// master that does not stop is left running.
    ///
    /// # Panics
    ///
    /// Does not intentionally panic.
    pub fn stop(&self, data_dir: &Path) -> Result<StopOutcome, Error> {
        let mut command = Command::new(&self.executable);
        command
            .arg("--data-dir")
            .arg(data_dir)
            .args(["stop", "--porcelain", "--timeout-ms"])
            .arg(STOP_TIMEOUT.as_millis().to_string());
        let finished = exec::run(&mut command, STOP_TIMEOUT)?;
        if !finished.status.success() {
            return Err(failure(&finished, "the master could not be stopped"));
        }
        let values = pairs(&finished.stdout);
        match values.state {
            Some("stopped") => Ok(StopOutcome::Stopped { pid: values.pid }),
            Some("not-running") => Ok(StopOutcome::NotRunning),
            _ => Err(process_err!(
                Control,
                "unexpected answer to the stop request"
            )),
        }
    }
}

/// What is running on a data directory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LocalMasterStatus {
    /// No master holds the data directory.
    Stopped,
    /// A master holds it.
    Running(RunningMaster),
}

/// A running local master.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunningMaster {
    pid: Option<u32>,
    listen: SocketAddr,
    version: String,
    log: PathBuf,
}

impl RunningMaster {
    /// The process id; unknown on Windows, where the lock file cannot be read.
    pub const fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// The address from the master's configuration, which the master listens on.
    pub const fn listen(&self) -> SocketAddr {
        self.listen
    }

    /// The version of the `hn-code-master` executable that answered.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// The master's log file.
    pub fn log(&self) -> &Path {
        &self.log
    }
}

/// The result of a stop request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopOutcome {
    /// No master was running; nothing changed.
    NotRunning,
    /// The master shut down; its pid when known.
    Stopped { pid: Option<u32> },
}

/// The log file of the master of `data_dir`.
pub fn master_log_path(data_dir: &Path) -> PathBuf {
    data_dir.join("logs").join("master.log")
}

/// Whether a master holds `data_dir`.
///
/// Runs `hn-code-master status` from [`LocalMaster::locate`]; blocks for at most a few
/// seconds and has no cancellation point.
///
/// # Errors
///
/// As [`LocalMaster::status`].
///
/// # Panics
///
/// Does not intentionally panic.
pub fn local_master_status(data_dir: &Path) -> Result<LocalMasterStatus, Error> {
    LocalMaster::locate().status(data_dir)
}

/// Gracefully stops the master of `data_dir` and waits until it has exited.
///
/// Runs `hn-code-master stop` from [`LocalMaster::locate`]: the master drains its
/// connections and releases the data directory. Blocks up to the drain bound (15 s plus
/// a margin) and has no cancellation point. Stopping a stopped master succeeds with
/// [`StopOutcome::NotRunning`].
///
/// # Errors
///
/// As [`LocalMaster::stop`].
///
/// # Panics
///
/// Does not intentionally panic.
pub fn stop_local_master(data_dir: &Path) -> Result<StopOutcome, Error> {
    LocalMaster::locate().stop(data_dir)
}

fn failure(finished: &exec::Finished, fallback: &str) -> Error {
    process_err!(
        Control,
        finished.cause().unwrap_or_else(|| fallback.to_owned())
    )
}

struct Pairs<'a> {
    state: Option<&'a str>,
    pid: Option<u32>,
    listen: Option<&'a str>,
    version: Option<&'a str>,
    log: Option<&'a str>,
}

fn pairs(text: &str) -> Pairs<'_> {
    let mut found = Pairs {
        state: None,
        pid: None,
        listen: None,
        version: None,
        log: None,
    };
    for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
        match key {
            "state" => found.state = Some(value),
            "pid" => found.pid = value.parse().ok(),
            "listen" => found.listen = Some(value),
            "version" => found.version = Some(value),
            "log" => found.log = Some(value),
            _ => {}
        }
    }
    found
}

fn parse_status(text: &str) -> Result<LocalMasterStatus, Error> {
    let values = pairs(text);
    match values.state {
        Some("stopped") => Ok(LocalMasterStatus::Stopped),
        Some("running") => {
            let listen = values
                .listen
                .and_then(|listen| listen.parse().ok())
                .ok_or_else(|| process_err!(Control, "master status has no listen address"))?;
            Ok(LocalMasterStatus::Running(RunningMaster {
                pid: values.pid,
                listen,
                version: values.version.unwrap_or_default().to_owned(),
                log: values.log.map(PathBuf::from).unwrap_or_default(),
            }))
        }
        _ => Err(process_err!(Control, "master status output is invalid")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_running_and_stopped_status() {
        assert_eq!(
            parse_status("state=stopped\n").unwrap(),
            LocalMasterStatus::Stopped
        );
        let LocalMasterStatus::Running(master) =
            parse_status("state=running\npid=7\nlisten=127.0.0.1:9\nversion=1\nlog=/l\n").unwrap()
        else {
            panic!("not running");
        };
        assert_eq!(master.pid(), Some(7));
        assert_eq!(master.listen().port(), 9);
    }

    #[test]
    fn rejects_malformed_status() {
        for text in [
            "",
            "state=running\n",
            "state=running\nlisten=nope\n",
            "x=y\n",
        ] {
            let error = parse_status(text).unwrap_err();
            assert_eq!(error.kind(), crate::ErrorKind::Control, "{text:?}");
        }
    }

    #[test]
    fn missing_executable_is_an_io_error() {
        let master = LocalMaster::at("missing-hn-code-master-executable");
        assert_eq!(
            master.status(Path::new("data")).unwrap_err().kind(),
            crate::ErrorKind::Io
        );
        assert_eq!(
            master.stop(Path::new("data")).unwrap_err().kind(),
            crate::ErrorKind::Io
        );
    }
}
