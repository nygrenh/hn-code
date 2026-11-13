//! `tau-gui`: the Tau desktop client.
#![forbid(unsafe_code)]

use std::process::ExitCode;

error_base::define_error!(Error, ErrorKind, gui_err { Window });

mod app;
mod prelude;

#[cfg(test)]
mod tests;

fn main() -> ExitCode {
    process_base::init_tracing(0);
    match app::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            process_base::report_error(&error);
            ExitCode::FAILURE
        }
    }
}
