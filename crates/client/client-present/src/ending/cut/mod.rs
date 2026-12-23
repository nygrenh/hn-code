//! Why the last reply was cut off, and what the user can do.
use crate::prelude::*;

use client_state::re_exports::{OutputLimit, ReplyCut};

use crate::local_server::grouped;

/// Says what cut the last reply off, with the numbers that were reported.
pub fn reply_cut(cut: ReplyCut) -> Wording {
    let ReplyCut::OutputLimit {
        output_tokens,
        reasoning_tokens,
        limit,
    } = cut
    else {
        return Wording::label("The provider's content filter stopped the reply")
            .with_detail("Rephrase your message, or choose another model.")
            .with_next(NextStep::ChooseModel);
    };
    let wrote = written(output_tokens, reasoning_tokens);
    let label = Wording::label("The reply reached its output limit");
    match limit {
        OutputLimit::Profile { tokens } => label
            .with_detail(format!(
                "{wrote} The profile allows {}. Raise that limit in the profile's settings, or \
                 send a message to continue.",
                grouped(tokens)
            ))
            .with_next(NextStep::ReviewProfile),
        OutputLimit::ContextWindow { tokens } => label
            .with_detail(format!(
                "{wrote} The conversation now fills the model's context window of {} tokens. \
                 Start a new session, or choose a model with a larger window.",
                grouped(tokens)
            ))
            .with_next(NextStep::NewSession),
        OutputLimit::Provider => label
            .with_detail(format!(
                "{wrote} The provider or its server set this limit, not hn-code. Raise it there, \
                 set a higher output limit in the profile, or send a message to continue."
            ))
            .with_next(NextStep::ReviewProfile),
        OutputLimit::Unknown => label
            .with_detail(
                "The provider did not report how long the reply was. Check the output limit in \
                 the profile and on the server, or send a message to continue.",
            )
            .with_next(NextStep::ReviewProfile),
    }
}

fn written(output: u64, reasoning: u64) -> String {
    let output_text = grouped(output);
    if reasoning == 0 {
        format!("It stopped after {output_text} tokens.")
    } else if reasoning >= output {
        format!("It stopped after {output_text} tokens, all of them reasoning.")
    } else {
        format!(
            "It stopped after {output_text} tokens, {} of them reasoning.",
            grouped(reasoning)
        )
    }
}
