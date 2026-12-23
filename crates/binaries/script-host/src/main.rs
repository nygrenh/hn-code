//! One-shot Monty script helper.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    host_err {
        Check,
        Checker,
        Value,
        Nesting,
        Protocol,
        Runtime,
        Io,
        Aborted
    }
);

mod parent;
mod preflight;
mod prelude;
mod runner;
mod shape;
mod sites;
mod values;
mod wire;

/// The name scripts and diagnostics know the source by.
const SCRIPT: &str = "script.py";

#[global_allocator]
static ALLOC: monty_alloc::LimitedAllocator = monty_alloc::LimitedAllocator;

fn main() -> std::process::ExitCode {
    runner::main()
}
