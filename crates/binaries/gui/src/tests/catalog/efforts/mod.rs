#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::ReasoningLevel;

#[test]
fn profile_effort_picker_offers_xhigh_and_max() {
    assert_eq!(
        crate::profiles::efforts(),
        [
            ReasoningLevel::Minimal,
            ReasoningLevel::Low,
            ReasoningLevel::Medium,
            ReasoningLevel::High,
            ReasoningLevel::XHigh,
            ReasoningLevel::Max,
        ]
    );
}
