//! `hn-code-gui`: the hn-code desktop client.
//!
//! The shell renders `hn-code-client-state` view types: a session sidebar, a tiling
//! dock with the conversation pane, a command palette and settings. It runs the
//! client runtime for every master paired with `hn-code masters add`, sharing the
//! CLI's config directory; `--demo` shows built-in sample content instead.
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
        Runtime,
        Graphics
    }
);

mod anim;
mod app;
mod approvals;
mod args;
mod clear;
mod config;
mod connection;
mod conversation;
mod defaults;
mod demo;
mod diff;
mod dock;
mod environment;
mod errors;
mod files;
mod folder_pick;
mod fonts;
mod form;
mod gallery;
mod icons;
mod labels;
mod launch;
mod layouts;
mod live;
mod logo;
mod model;
mod model_servers;
mod new_session;
mod palette;
mod perf;
mod persist;
mod plans;
mod prelude;
mod profiles;
mod projects;
mod queue;
mod renderer;
mod session_ui;
mod settings;
mod setup;
mod sidebar;
mod theme;
mod ui;
mod units;
mod wizard;

mod choices;
mod summaries;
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
    let plan = renderer::Plan::read();
    if plan == renderer::Plan::Start {
        // Comes back only if the exec failed; the window then opens with iced's own choice.
        let error = renderer::exec(0);
        tracing::warn!(%error, "renderer selection failed");
    }
    if matches!(plan, renderer::Plan::Step(_)) {
        renderer::keep_name();
    }
    if options.clear
        && let Err(error) = clear_local_state(options.config_dir.as_deref())
    {
        process_base::report_error(&error);
        return ExitCode::FAILURE;
    }
    match app::run(options, plan.backend()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            if error.kind() == ErrorKind::Graphics
                && let Some(next) = plan.next()
            {
                let error = renderer::exec(next);
                tracing::error!(%error, "could not try another renderer");
            }
            process_base::report_error(&error);
            ExitCode::FAILURE
        }
    }
}

/// Runs `--clear` over the directories this run would use.
fn clear_local_state(explicit: Option<&std::path::Path>) -> Result<(), Error> {
    let config = config::config_dir(explicit).ok_or_else(|| {
        gui_err!(
            LocalState,
            "no config directory: set HN_CODE_CONFIG_DIR or --config-dir"
        )
    })?;
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from);
    clear::clear(
        config::data_dir().as_deref(),
        &config,
        home.as_deref(),
        &process_base::LocalMaster::locate(),
        &mut |line| println!("{line}"),
    )
}
