//! Logs panics with location and backtrace before the previous hook runs.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::backtrace::Backtrace;
use std::panic::PanicHookInfo;

use observe_base::tracing::error;

/// Chains a hook that logs each panic through `tracing`, then runs the previous hook.
///
/// Process-global: [`crate::init_tracing`] installs it once.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log_panic(info);
        previous(info);
    }));
}

fn log_panic(info: &PanicHookInfo<'_>) {
    let payload = info.payload();
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("non-string panic payload");
    let location = info
        .location()
        .map_or_else(|| String::from("unknown"), ToString::to_string);
    let thread = std::thread::current();
    let backtrace = Backtrace::force_capture();
    error!(
        thread = thread.name().unwrap_or("unnamed"),
        %location,
        %backtrace,
        "panic: {message}"
    );
}
