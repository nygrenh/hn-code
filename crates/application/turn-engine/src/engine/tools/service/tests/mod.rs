#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::{ToolOutcome, ToolStatus};

use super::{AbortReason, Latch, conclude};

/// A script can end by an error in the moment a call is denied or the user stops it.
#[test]
fn a_form_is_hidden_after_a_stop_or_a_denial() {
    let summary = "script.py:1:1: KeyError: a\n[kept: run_command \"x\", 1 KB, exit 0: recall(\"00000000\")]\n[form of its `output`]\n  | JSON text\n[recalled 1]";
    for (reason, form, kept) in [
        (None, true, true),
        (Some(AbortReason::Ended), true, true),
        (Some(AbortReason::Failed), true, true),
        (Some(AbortReason::Permission), false, true),
        (Some(AbortReason::Deadline), false, true),
        (Some(AbortReason::Steer), false, true),
        (Some(AbortReason::Halt), false, false),
    ] {
        let status = ToolStatus::Error {
            message: "KeyError".to_owned(),
        };
        let latch = reason.map(|reason| Latch {
            reason,
            detail: "why".to_owned(),
        });
        let told = conclude(ToolOutcome::new(status, summary), latch);
        let told = told.summary();
        assert_eq!(told.contains("[form of"), form, "{reason:?}: {told}");
        assert_eq!(told.contains("  | JSON"), form, "{reason:?}: {told}");
        assert_eq!(told.contains("[kept: "), kept, "{reason:?}: {told}");
        assert!(told.contains("KeyError") && told.contains("[recalled 1]"));
    }
}
