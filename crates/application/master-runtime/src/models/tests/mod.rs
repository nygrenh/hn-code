#![expect(
    unused_imports,
    reason = "convention prelude import; these tests use no prelude item"
)]
use crate::prelude::*;

use catalog::{ContextWindowTokens, MaxOutputTokens, ProfileParams};

use super::{BYTES_PER_TOKEN, DEFAULT_CONTEXT_BYTES, context_budget};

#[test]
fn configured_output_reserves_space_from_the_context_window() {
    let budget = context_budget(ProfileParams {
        context_window_tokens: Some(ContextWindowTokens::try_from(4096).unwrap()),
        max_output_tokens: Some(MaxOutputTokens::try_from(1024).unwrap()),
        ..ProfileParams::default()
    });

    assert_eq!(budget.effective_bytes(), 3072 * BYTES_PER_TOKEN);
}

#[test]
fn no_output_cap_keeps_the_entire_configured_context_window() {
    let budget = context_budget(ProfileParams {
        context_window_tokens: Some(ContextWindowTokens::try_from(4096).unwrap()),
        ..ProfileParams::default()
    });

    assert_eq!(budget.effective_bytes(), 4096 * BYTES_PER_TOKEN);
}

#[test]
fn no_context_window_keeps_the_default_budget_even_with_an_output_cap() {
    let budget = context_budget(ProfileParams {
        max_output_tokens: Some(MaxOutputTokens::try_from(1024).unwrap()),
        ..ProfileParams::default()
    });

    assert_eq!(budget.effective_bytes(), DEFAULT_CONTEXT_BYTES);
}

#[test]
fn output_cap_at_or_above_window_leaves_no_budget_for_older_history() {
    let budget = context_budget(ProfileParams {
        context_window_tokens: Some(ContextWindowTokens::try_from(4096).unwrap()),
        max_output_tokens: Some(MaxOutputTokens::try_from(4096).unwrap()),
        ..ProfileParams::default()
    });

    assert_eq!(budget.effective_bytes(), 0);
}
