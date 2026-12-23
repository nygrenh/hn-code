//! What the scan for a model server on this computer found.
use crate::prelude::*;

use std::fmt::Display;

use client_state::view::LocalServerFinding;

use crate::plural;

/// The scan result in words; `next` is [`NextStep::Retry`] when nothing was found.
pub fn local_server(finding: &LocalServerFinding) -> Wording {
    match finding {
        LocalServerFinding::Found { base_url, models } => {
            let count = u64::try_from(models.len()).unwrap_or(u64::MAX);
            let models = if count == 0 {
                String::from("it does not list its models")
            } else {
                plural(count, "model", "models")
            };
            Wording::label("Found a model server on this computer")
                .with_detail(format!("{base_url} ({models})"))
        }
        LocalServerFinding::NeedsKey { base_url } => {
            Wording::label("A model server on this computer needs an API key").with_detail(format!(
                "It answered at {base_url}. Enter its key to list models."
            ))
        }
        LocalServerFinding::NoneFound => Wording::label("No model server found on this computer")
            .with_detail(
                "Start your server (Ollama, LM Studio, llama.cpp and others work), \
                 then check again, or enter its address.",
            )
            .with_next(NextStep::Retry),
    }
}

/// The context size a server reports for a model, or nothing when it does not say.
pub fn reported_context(tokens: Option<u32>) -> Option<Wording> {
    let tokens = tokens?;
    Some(Wording::label("Context window").with_detail(format!(
        "{} tokens, reported by the server",
        grouped(tokens)
    )))
}

/// Writes a whole number with thousands separators.
pub(crate) fn grouped(value: impl Display) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}
