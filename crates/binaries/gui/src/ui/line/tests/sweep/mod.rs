//! A width change reshapes nothing, counted from cosmic-text's trace.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::{Line, context};
use crate::fonts;
use crate::tests::shaping::{self, shaped};

#[test]
fn a_width_sweep_shapes_nothing() {
    shaping::trace();
    fonts::install();

    for text in [
        "A title that is far too wide to fit",
        "crates/שלום/مرحبا/e\u{301}漢字.rs",
    ] {
        let line = Line::new(context(), text);
        let mut cache = None;
        line.arrange(&mut cache, 1000.0);
        assert!(!shaped().is_empty(), "the trace sees the first shape");
        for width in (0_u16..400).chain((0..400).rev()) {
            line.arrange(&mut cache, f32::from(width));
        }
        assert_eq!(shaped(), Vec::<String>::new(), "{text}");
    }
}
