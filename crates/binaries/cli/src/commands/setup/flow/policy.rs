//! Steps of the device-invite and session-settings wizards.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use tui_wizard::{Answer, Select, SelectItem, Step, TextInput};

/// The plain name of a mode key.
pub(in crate::commands::setup) fn mode_label(key: &str) -> &'static str {
    match key {
        "plan" => "Plan first",
        "ask" => "Answer questions",
        _ => "Do the work",
    }
}

pub(super) fn invite_steps() -> Vec<Step> {
    vec![
        Step::text(
            "invite_label",
            "Who is the link for?",
            TextInput::new().initial("new device"),
        )
        .help("A note for yourself, such as \"work laptop\". It shows in the list of links.")
        .review_as("For")
        .validate(|_, answer| match answer {
            Answer::Text(label) if label.trim().is_empty() => Err("Write a short note.".to_owned()),
            Answer::Text(label) if label.trim().chars().count() > 64 => {
                Err("Use at most 64 characters.".to_owned())
            }
            _ => Ok(()),
        }),
        Step::select(
            "invite_lifetime",
            "How long should the link work?",
            Select::new()
                .item(
                    SelectItem::new("600", "10 minutes")
                        .describe("Enough to type it on the other device."),
                )
                .item(SelectItem::new("900", "15 minutes"))
                .item(
                    SelectItem::new("60", "1 minute").describe("For when you are ready right now."),
                )
                .default_key("600"),
        )
        .help("The link works once, and only until this time is up.")
        .review_as("Valid for"),
    ]
}

pub(super) fn policy_steps() -> Vec<Step> {
    let keep = || Select::new().item(SelectItem::new("keep", "Keep as it is"));
    vec![
        Step::select(
            "policy_session",
            "Which session?",
            Select::new().auto_skip_single(),
        )
        .review_as("Session"),
        Step::select(
            "policy_mode",
            "How should hn-code work?",
            keep().default_key("keep"),
        )
        .help("Applies before your next message.")
        .review_as("Mode"),
        Step::select("policy_model", "Which model?", keep().default_key("keep")).review_as("Model"),
        Step::select(
            "policy_timeout",
            "How long may a question wait for you?",
            keep()
                .item(SelectItem::new("60", "1 minute"))
                .item(SelectItem::new("300", "5 minutes"))
                .item(SelectItem::new("3600", "1 hour"))
                .item(SelectItem::new("none", "No limit").describe("Wait until you answer."))
                .default_key("keep"),
        )
        .help("hn-code asks before risky actions. This is how long hn-code waits for your answer.")
        .review_as("Wait for answers"),
    ]
}
