//! One-shot Monty script helper.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    host_err {
        Check,
        Value,
        Protocol,
        Runtime,
        Io,
        Aborted
    }
);

mod admission;
mod parent;
mod prelude;
mod runner;
mod values;
mod wire;

#[global_allocator]
static ALLOC: monty_alloc::LimitedAllocator = monty_alloc::LimitedAllocator;

fn main() -> std::process::ExitCode {
    runner::main()
}
