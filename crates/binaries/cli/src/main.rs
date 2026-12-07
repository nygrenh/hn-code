//! `hn-code`: the hn-code command-line client.
//!
//! Without a subcommand it opens a session in the inline terminal UI, or
//! follows it through the plain sink when stdout is not a terminal. Every
//! subcommand runs on the same client runtime and works without the UI;
//! `--json` prints a machine-readable result. Exit codes are listed in [`exit`].
#![forbid(unsafe_code)]

use std::process::ExitCode;

error_base::define_error!(
    Error,
    ErrorKind,
    cli_err {
        Usage,
        Config,
        LocalStore,
        Unreachable,
        Pairing,
        Rejected,
        ApprovalResolved,
        Conflict,
        Timeout,
        Interrupted,
        Terminal,
        Runtime,
    }
);

mod approval;
mod args;
mod client;
mod commands;
mod config;
mod error;
mod exit;
mod invite;
mod output;
mod plain;
mod prelude;
mod secret;
mod store;
mod tui;

#[cfg(test)]
mod tests;

fn main() -> ExitCode {
    let cli = match args::parse(std::env::args_os()) {
        Ok(cli) => cli,
        Err(parsed) => return parsed.report(),
    };
    process_base::init_tracing(cli.verbose);
    let json = cli.json;
    if cli.reset_db {
        // Reset runs synchronously before creating an async runtime or opening keys.
        return match config::Settings::resolve(cli.config_dir, cli.timeout)
            .and_then(|settings| store::reset(&settings))
            .and_then(|report| {
                if json {
                    output::json_line(&report.json())
                } else {
                    output::line(&report.text())
                }
            }) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => ExitCode::from(error::report(&error, json).code()),
        };
    }
    let result = process_base::block_on(commands::run(cli));
    let exit = match result {
        Ok(Ok(exit)) => exit,
        Ok(Err(error)) => error::report(&error, json),
        Err(error) => {
            let error = cli_err!(Runtime, "async runtime could not start", error);
            error::report(&error, json)
        }
    };
    ExitCode::from(exit.code())
}
