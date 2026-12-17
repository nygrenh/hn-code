//! The runs cosmic-text shaped, read from its trace records.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::cell::RefCell;
use std::sync::Once;

thread_local! {
    static SHAPED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

struct Shaping;

impl log::Log for Shaping {
    fn enabled(&self, data: &log::Metadata<'_>) -> bool {
        data.target().starts_with("cosmic_text::shape")
    }

    fn log(&self, record: &log::Record<'_>) {
        let line = record.args().to_string();
        if self.enabled(record.metadata())
            && let Some(run) = line.trim_start().strip_prefix("Run ")
        {
            SHAPED.with_borrow_mut(|runs| runs.push(run.to_owned()));
        }
    }

    fn flush(&self) {}
}

/// Starts recording; only text with non-ASCII characters is traced.
pub(crate) fn trace() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        log::set_logger(&Shaping).expect("the only logger");
        log::set_max_level(log::LevelFilter::Trace);
    });
}

/// Takes the runs shaped on this thread since the last call.
pub(crate) fn shaped() -> Vec<String> {
    SHAPED.take()
}

/// The text of a run record.
pub(crate) fn text(run: &str) -> &str {
    run.split_once(": '")
        .map_or("", |(_, rest)| rest)
        .trim_end_matches('\'')
}
