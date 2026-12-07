//! Tests: pure state transitions, vt100 renders and a scripted run.
use crate::prelude::*;

use crate::{
    Column, Confirm, Done, Effect, Progress, Review, SearchList, SearchRow, SecretInput, Select,
    SelectItem, Step, TermSize, TextInput, Wizard, paint, render,
};

mod e2e;
mod render_tests;
mod state;

pub(super) fn key(wizard: &mut Wizard, key: Key) -> Vec<Effect> {
    wizard.handle(Input::Key(key))
}

pub(super) fn keys(wizard: &mut Wizard, keys: &[Key]) {
    for k in keys {
        key(wizard, *k);
    }
}

pub(super) fn typed(wizard: &mut Wizard, text: &str) {
    for c in text.chars() {
        key(wizard, Key::Char(c));
    }
}

pub(super) fn row(key: &str, cells: &[&str]) -> SearchRow {
    SearchRow {
        key: key.to_owned(),
        cells: cells.iter().map(|c| (*c).to_owned()).collect(),
    }
}

/// Provider, name, key, model catalogue, streaming, review, submit, done.
pub(super) fn profile_wizard() -> Wizard {
    let providers = Select::new()
        .item(SelectItem::new("openai", "OpenAI").describe("Hosted models from OpenAI"))
        .item(SelectItem::new("openrouter", "OpenRouter").describe("Many providers, one key"))
        .default_key("openrouter");
    let columns = vec![
        Column::new("Model").max_width(30),
        Column::new("Context").right(),
        Column::new("Price").right(),
        Column::new("Tags"),
    ];
    Wizard::new(
        "Add a model",
        vec![
            Step::select("provider", "Which provider?", providers)
                .help("hn-code talks to the provider for you.")
                .review_as("Provider"),
            Step::text(
                "name",
                "Name this model",
                TextInput::new()
                    .initial("my-model")
                    .placeholder("a short name"),
            )
            .review_as("Name")
            .validate(|_, answer| match answer {
                Answer::Text(text) if text.trim().is_empty() => {
                    Err("Give the model a name.".to_owned())
                }
                _ => Ok(()),
            }),
            Step::secret(
                "key",
                "API key",
                SecretInput::new().placeholder("paste your key"),
            )
            .review_as("API key"),
            Step::search("model", "Pick a model", SearchList::new(columns)).review_as("Model"),
            Step::confirm("stream", "Stream replies?", Confirm::new(true)).review_as("Streaming"),
            Step::review("review", "Check your choices", Review::new("Create model")),
            Step::progress(
                "submit",
                "Creating",
                Progress::new(&["Save the profile", "Check the connection"]),
            ),
            Step::done(
                "done",
                "Done",
                Done::new("Model ready").line("Run hn-code to start chatting."),
            ),
        ],
    )
}

/// The terminal text of `wizard` at `cols` x `rows`, through a vt100 emulator.
pub(super) fn screen(wizard: &Wizard, cols: u16, rows: u16) -> String {
    emulate(wizard, cols, rows).screen().contents()
}

pub(super) fn emulate(wizard: &Wizard, cols: u16, rows: u16) -> vt100::Parser {
    let size = TermSize::new(cols, rows);
    let mut parser = vt100::Parser::new(rows, cols, 0);
    parser.process(&paint(&render(wizard, size), size));
    parser
}
