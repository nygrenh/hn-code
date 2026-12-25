//! Model servers: what one takes at a time and who goes next.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::view::{ModelServerSettings, QueueOrder};

use crate::{Case, Wording, plural};

/// How many requests a server gets at the same time.
pub fn requests_at_once(limit: Option<u16>) -> String {
    match limit {
        None => "No limit on requests at once".to_owned(),
        Some(1) => "One request at a time".to_owned(),
        Some(limit) => format!("{limit} requests at a time"),
    }
}

/// Who goes next, and what that means for a waiting response.
pub fn queue_order(order: QueueOrder) -> Wording {
    match order {
        QueueOrder::ToEnd => Wording::label("Finish one response first").with_detail(
            "One response finishes before the next starts. While a tool runs long, the next one goes \
             ahead and finishes first.",
        ),
        QueueOrder::TakeTurns => Wording::label("Take turns")
            .with_detail("A response goes to the back of the queue after each step."),
        QueueOrder::Unknown(_) => Wording::label("Unknown order"),
    }
}

/// How long a started request may take to the first word.
pub fn first_token_limit(secs: u32) -> String {
    let time = match (secs / 60, secs % 60) {
        (0, secs) => plural(secs.into(), "second", "seconds"),
        (minutes, 0) => plural(minutes.into(), "minute", "minutes"),
        (minutes, secs) => format!(
            "{} {}",
            plural(minutes.into(), "minute", "minutes"),
            plural(secs.into(), "second", "seconds")
        ),
    };
    format!("first word within {time}")
}

/// The settings of a server in one line.
pub fn model_server_settings(settings: &ModelServerSettings) -> String {
    format!(
        "{}, {}, {}",
        requests_at_once(settings.requests_at_once),
        queue_order(settings.order).headline(Case::Lower),
        first_token_limit(settings.first_token_secs)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_read_as_one_line() {
        let settings = ModelServerSettings {
            requests_at_once: Some(1),
            order: QueueOrder::ToEnd,
            first_token_secs: 1_800,
        };
        assert_eq!(
            model_server_settings(&settings),
            "One request at a time, finish one response first, first word within 30 minutes"
        );
        let open = ModelServerSettings {
            requests_at_once: None,
            order: QueueOrder::TakeTurns,
            first_token_secs: 61,
        };
        assert_eq!(
            model_server_settings(&open),
            "No limit on requests at once, take turns, first word within 1 minute 1 second"
        );
    }
}
