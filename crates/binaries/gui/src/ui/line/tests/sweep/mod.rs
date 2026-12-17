//! A width change reshapes nothing, counted from cosmic-text's trace.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::cell::Cell;

use super::{Line, context};
use crate::fonts;

thread_local! {
    static SHAPED: Cell<usize> = const { Cell::new(0) };
}

struct Shaping;

impl log::Log for Shaping {
    fn enabled(&self, data: &log::Metadata<'_>) -> bool {
        data.target().starts_with("cosmic_text::shape")
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata())
            && record.args().to_string().trim_start().starts_with("Run ")
        {
            SHAPED.set(SHAPED.get() + 1);
        }
    }

    fn flush(&self) {}
}

#[test]
fn a_width_sweep_shapes_nothing() {
    log::set_logger(&Shaping).expect("the only logger");
    log::set_max_level(log::LevelFilter::Trace);
    fonts::install();

    for text in [
        "A title that is far too wide to fit",
        "crates/שלום/مرحبا/e\u{301}漢字.rs",
    ] {
        let line = Line::new(context(), text);
        let mut cache = None;
        line.arrange(&mut cache, 1000.0);
        assert!(SHAPED.replace(0) > 0, "the trace sees the first shape");
        for width in (0_u16..400).chain((0..400).rev()) {
            line.arrange(&mut cache, f32::from(width));
        }
        assert_eq!(SHAPED.get(), 0, "{text}");
    }
}
