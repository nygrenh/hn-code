#![expect(
    unused_imports,
    reason = "convention prelude import; these tests use no prelude item"
)]
use crate::prelude::*;

use catalog::{ContextWindow, ContextWindowTokens, MaxOutputTokens, ProfileParams, WindowSource};
use session_runtime::re_exports::{ASSUMED_BYTES_PER_TOKEN, ContextBudget};

use super::{MAX_REPLY_RESERVE, context_budget};

fn window(tokens: u32) -> ContextWindow {
    ContextWindow {
        tokens: ContextWindowTokens::try_from(tokens).unwrap(),
        source: WindowSource::User,
    }
}

#[test]
fn configured_output_reserves_space_from_the_context_window() {
    let budget = context_budget(ProfileParams {
        context_window: Some(window(4096)),
        max_output_tokens: Some(MaxOutputTokens::try_from(1024).unwrap()),
        ..ProfileParams::default()
    });

    assert_eq!(budget.effective_bytes(), 3072 * ASSUMED_BYTES_PER_TOKEN);
}

#[test]
fn no_output_cap_keeps_a_share_of_the_window_for_the_reply() {
    let budget = context_budget(ProfileParams {
        context_window: Some(window(4096)),
        ..ProfileParams::default()
    });

    assert_eq!(budget.effective_bytes(), 3584 * ASSUMED_BYTES_PER_TOKEN);

    let large = context_budget(ProfileParams {
        context_window: Some(window(1_000_000)),
        ..ProfileParams::default()
    });
    assert_eq!(
        large.effective_bytes(),
        (1_000_000 - MAX_REPLY_RESERVE) * ASSUMED_BYTES_PER_TOKEN
    );
}

#[test]
fn no_context_window_keeps_the_default_budget_even_with_an_output_cap() {
    let budget = context_budget(ProfileParams {
        max_output_tokens: Some(MaxOutputTokens::try_from(1024).unwrap()),
        ..ProfileParams::default()
    });

    assert_eq!(
        budget.effective_bytes(),
        ContextBudget::default().effective_bytes()
    );
}

#[test]
fn output_cap_at_or_above_window_leaves_no_budget_for_older_history() {
    let budget = context_budget(ProfileParams {
        context_window: Some(window(4096)),
        max_output_tokens: Some(MaxOutputTokens::try_from(4096).unwrap()),
        ..ProfileParams::default()
    });

    assert_eq!(budget.effective_bytes(), 0);
}
