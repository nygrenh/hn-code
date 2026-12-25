#![expect(
    unused_imports,
    reason = "convention prelude import; these tests use no prelude item"
)]
use crate::prelude::*;

use catalog::{ContextWindow, ContextWindowTokens, MaxOutputTokens, ProfileParams, WindowSource};
use session_runtime::re_exports::ContextBudget;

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

    assert_eq!(budget.input_limit(), 3072);
}

#[test]
fn no_output_cap_keeps_a_share_of_the_window_for_the_reply() {
    let budget = context_budget(ProfileParams {
        context_window: Some(window(4096)),
        ..ProfileParams::default()
    });

    assert_eq!(budget.input_limit(), 3584);

    let large = context_budget(ProfileParams {
        context_window: Some(window(1_000_000)),
        ..ProfileParams::default()
    });
    assert_eq!(large.input_limit(), 1_000_000 - MAX_REPLY_RESERVE);
}

#[test]
fn no_context_window_keeps_the_default_budget_even_with_an_output_cap() {
    let budget = context_budget(ProfileParams {
        max_output_tokens: Some(MaxOutputTokens::try_from(1024).unwrap()),
        ..ProfileParams::default()
    });

    assert_eq!(budget.input_limit(), ContextBudget::default().input_limit());
}

#[test]
fn an_output_cap_leaves_at_least_half_the_window_for_the_conversation() {
    let budget = context_budget(ProfileParams {
        context_window: Some(window(4096)),
        max_output_tokens: Some(MaxOutputTokens::try_from(4096).unwrap()),
        ..ProfileParams::default()
    });

    assert_eq!(budget.input_limit(), 2048);
}
