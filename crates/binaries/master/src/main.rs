//! Stub entry point while the master binary is rebuilt for v10.

#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    eprintln!("tau is being rebuilt (v10); see docs/architecture.md");
    ExitCode::FAILURE
}
