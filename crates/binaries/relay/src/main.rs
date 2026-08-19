#![forbid(unsafe_code)]

use std::process::ExitCode;

error_base::define_error!(Error, ErrorKind, relay_err { Unsupported });

/// Reports that the relay product surface is not available in this prerelease.
///
/// The binary deliberately does not bind a socket or advertise a health
/// endpoint until the relay protocol, authorization, and lifecycle contracts
/// are defined.
fn run() -> Result<(), Error> {
    Err(relay_err!(
        Unsupported,
        "relay service is not implemented in this prerelease"
    ))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("tau-relay: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operational_invocation_is_explicitly_unsupported() {
        let error = run().expect_err("relay must not report successful startup");

        assert_eq!(error.kind(), ErrorKind::Unsupported);
        assert_eq!(
            error.to_string(),
            "relay service is not implemented in this prerelease"
        );
    }
}
