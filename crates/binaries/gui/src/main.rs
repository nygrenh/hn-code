//! `hn-code-gui`: the hn-code desktop client.
//!
//! The shell renders `hn-code-client-state` view types: a session sidebar, a tiling
//! dock with the conversation pane, a command palette and settings. It runs the
//! client runtime for every master paired with `hn-code masters add`, sharing the
//! CLI's config directory; `--demo` shows built-in sample content instead.
#![allow(dead_code, reason = "components are first used by the gallery")]
#![forbid(unsafe_code)]
#![deny(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::use_debug
)]

use std::process::ExitCode;

error_base::define_error!(
    Error,
    ErrorKind,
    gui_err {
        Usage,
        Window,
        LocalState,
        LocalStore,
        Runtime
    }
);

mod anim;
mod app;
mod approvals;
mod args;
mod config;
mod connection;
mod conversation;
mod demo;
mod diff;
mod dock;
mod errors;
mod form;
mod icons;
mod labels;
mod layouts;
mod live;
mod model;
mod notify;
mod onboarding;
mod palette;
mod persist;
mod prelude;
mod profiles;
mod projects;
mod queue;
mod session_ui;
mod settings;
mod sidebar;
mod theme;
mod ui;
mod units;
mod wizard;

#[cfg(test)]
mod tests;

fn main() -> ExitCode {
    let options = match args::parse(std::env::args().skip(1)) {
        Ok(args::Parsed::Run(options)) => options,
        Ok(args::Parsed::ResetDb(dir)) => {
            return match config::reset_db(dir.as_deref()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    process_base::report_error(&error);
                    ExitCode::FAILURE
                }
            };
        }
        Ok(args::Parsed::Help) => {
            println!("{}", args::USAGE);
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("{error}\n\n{}", args::USAGE);
            return ExitCode::from(2);
        }
    };
    process_base::init_tracing(0);
    match app::run(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            process_base::report_error(&error);
            ExitCode::FAILURE
        }
    }
}
