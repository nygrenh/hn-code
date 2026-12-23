//! `hn-code-master`: composes and runs one hn-code master.
//!
//! `hn-code-master` (or `hn-code-master serve`) opens the data directory, starts the master
//! runtime, the protocol endpoint and the local admin socket, and drains them on SIGINT
//! or SIGTERM (Ctrl-C, console close or shutdown on Windows). `hn-code-master invite` prints one `hn-code://pair?…` link on stdout, asking a
//! running master over `admin.sock` or creating it offline. `hn-code-master status` and
//! `hn-code-master stop` inspect and stop the master of the data directory; `background`
//! starts a detached one on a persisted loopback port. `hn-code-master devices list`
//! prints the paired devices; `hn-code-master devices revoke <id>` revokes one, the last
//! included, through the running master's admin socket or offline. Configuration comes from flags, then `HN_CODE_*`
//! variables, then `master.toml` in the data directory.
//!
//! Exit codes: 0 success, 1 internal failure, 2 usage or configuration error, 3 data
//! directory locked by another master, 4 data directory or store failure, 5 the data
//! directory was moved, deleted or replaced while the master ran.
#![forbid(unsafe_code)]

use std::process::ExitCode;

error_base::define_error!(
    Error,
    ErrorKind,
    master_err {
        Usage,
        Config,
        DataDirLocked,
        DataDir,
        DataDirLost,
        Store,
        Runtime,
        Endpoint,
        Invite,
        UnknownDevice,
        Timeout,
    }
);

mod args;
mod background;
mod compose;
mod config;
mod control;
mod devices;
mod error;
mod invite;
mod prelude;
mod providers;
mod reset;
mod serve;
mod spools;

#[cfg(test)]
mod tests;

fn main() -> ExitCode {
    let cli = match args::parse(std::env::args_os()) {
        Ok(cli) => cli,
        Err(parsed) => return parsed.report(),
    };
    process_base::init_tracing(cli.verbose);
    if cli.reset_db {
        let path = match config::resolve_data_dir(cli.data_dir, &|name| std::env::var_os(name)) {
            Ok(path) => path,
            Err(error) => return error::report(&error),
        };
        return match process_base::block_on(reset::run(path.clone())) {
            Ok(Ok(())) => ExitCode::SUCCESS,
            Ok(Err(error)) => error::report_in(&error, &path, true),
            Err(error) => error::report(&master_err!(
                Runtime,
                "async runtime could not start",
                error
            )),
        };
    }
    let settings = match cli.settings() {
        Ok(settings) => settings,
        Err(error) => return error::report(&error),
    };
    let data_dir = settings.data_dir().to_path_buf();
    match process_base::block_on(args::run(cli.command, settings)) {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(error)) => error::report_in(&error, &data_dir, false),
        Err(error) => error::report(&master_err!(
            Runtime,
            "async runtime could not start",
            error
        )),
    }
}
