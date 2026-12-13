//! The model profile steps and the catalogue's rows.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::view::{
    ModelParam, ModelView, ReasoningChoice, ReasoningLevel, ReasoningRequirement,
    ReasoningSupportView, format_usd,
};
use tui_wizard::{
    Answer, Answers, Column, Confirm, SearchList, SearchRow, SecretInput, Select, SelectItem, Step,
    TextInput,
};

use super::Shared;

/// The provider chosen so far; OpenRouter until the user says otherwise.
pub(in crate::commands::setup) fn is_openai(answers: &Answers) -> bool {
    matches!(answers.choice("provider"), Some("openai" | "local"))
}

/// Whether the selected OpenAI-compatible endpoint is a local server.
pub(in crate::commands::setup) fn is_local(answers: &Answers) -> bool {
    answers.choice("provider") == Some("local")
}

pub(super) fn steps(shared: &Arc<Shared>) -> Vec<Step> {
    let providers = Select::new()
        .item(
            SelectItem::new("openrouter", "OpenRouter")
                .describe("One key, hundreds of models from many labs. Recommended."),
        )
        .item(SelectItem::new("openai", "OpenAI or compatible").describe(
            "OpenAI itself, or any server that speaks the OpenAI API, such as a local model.",
        ))
        .item(SelectItem::new("local", "Local model server").describe(
            "A model server on this computer or your network, using the OpenAI-compatible API.",
        ))
        .default_key("openrouter");
    let columns = vec![
        Column::new("Model").max_width(44),
        Column::new("Context").right(),
        Column::new("Price in / out per 1M").right(),
        Column::new("Tags"),
    ];
    let names = Arc::clone(shared);
    let local_models = Arc::clone(shared);
    vec![
        Step::select("provider", "Where do the models come from?", providers)
            .review_as("Provider"),
        Step::text(
            "base_url",
            "Server address",
            TextInput::new().placeholder("e.g. http://localhost:11434/v1 (empty for OpenAI)"),
        )
        .help("For a local server, use its address as seen by the hn-code server. NInfer runs at http://127.0.0.1:30000/v1 by default. Local discovery accepts HTTP(S) on literal loopback IPv4 or IPv6 addresses, with a root or /v1 path.")
        .review_as("Server address")
        .validate(|_, answer| match answer {
            Answer::Text(url)
                if !url.trim().is_empty()
                    && !(url.trim().starts_with("http://") || url.trim().starts_with("https://")) =>
            {
                Err("The address must start with http:// or https://.".to_owned())
            }
            _ => Ok(()),
        }),
        Step::secret("local_key", "Local server API key (optional)", SecretInput::new().placeholder("paste its key here, or leave empty"))
            .help("The key is sent to the hn-code server for model discovery and kept with the saved profile. Leave it empty if this server does not require authentication.")
            .review_as("API key"),
        Step::search(
            "model",
            "Pick a model",
            SearchList::new(columns).allow_custom("Use this model id:"),
        )
        .help("Type to search. Choose a listed model; OpenRouter also lets you enter a model id directly.")
        .review_as("Model")
        .validate(move |answers, answer| {
            if !is_local(answers) {
                return Ok(());
            }
            let id = match answer {
                Answer::Choice(id) | Answer::Text(id) => id,
                _ => return Err("Choose a model returned by the local server.".to_owned()),
            };
            let models = local_models
                .local_models
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if models.iter().any(|model| model.id == *id) {
                Ok(())
            } else {
                Err("Choose a model returned by the local server.".to_owned())
            }
        }),
        Step::text("model_id", "Model id", TextInput::new().placeholder("e.g. gpt-5"))
            .help("The exact id the server expects, such as gpt-5 or llama3.")
            .review_as("Model")
            .validate(|_, answer| match answer {
                Answer::Text(id) if id.trim().is_empty() => {
                    Err("Enter a model id.".to_owned())
                }
                Answer::Text(id) if id.trim().contains(char::is_whitespace) => {
                    Err("A model id has no spaces.".to_owned())
                }
                _ => Ok(()),
            }),
        Step::select(
            "reasoning",
            "How much should the model think?",
            Select::new()
                .item(SelectItem::new("default", "Let the model decide"))
                .default_key("default"),
        )
        .help("Only models that think use this; if unsure, keep \"Let the model decide\". More thinking can help on hard problems but is slower and costs more.")
        .review_as("Thinking")
        .unnumbered(),
        Step::confirm("use_context", "Use the server-reported context window?", Confirm::new(false))
            .help("The value reported by the model server is optional. hn-code uses it only if you opt in here.")
            .review_as("Use reported context window")
            .unnumbered(),
        Step::text("name", "Name this model setup", TextInput::new())
            .help("A short name you will see in lists, such as \"work\" or \"fast\".")
            .review_as("Name")
            .validate(move |_, answer| {
                let Answer::Text(name) = answer else {
                    return Ok(());
                };
                let name = name.trim();
                if name.is_empty() {
                    return Err("Give it a name.".to_owned());
                }
                if name.chars().count() > 64 {
                    return Err("Use at most 64 characters.".to_owned());
                }
                let taken = names
                    .profile_names
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .iter()
                    .any(|taken| taken.eq_ignore_ascii_case(name));
                if taken {
                    return Err(format!("A model setup named {name} already exists."));
                }
                Ok(())
            }),
        Step::secret("key", "API key", SecretInput::new().placeholder("paste your key here"))
            .help("The key is sent to your hn-code server and kept there. hn-code never shows it again. Leave it empty only for a server at your own address.")
            .review_as("API key")
            .validate(|answers, answer| {
                let Answer::Secret(key) = answer else {
                    return Ok(());
                };
                let own_server = is_openai(answers)
                    && answers.text("base_url").is_some_and(|url| !url.trim().is_empty());
                if key.is_empty() && !own_server {
                    return Err(
                        "This provider needs a key. Only a server at your own address can go without."
                            .to_owned(),
                    );
                }
                Ok(())
            }),
        Step::text(
            "fallbacks",
            "Backup models",
            TextInput::new().placeholder("e.g. vendor/model-a, vendor/model-b (optional)"),
        )
        .help("If the main model fails or is busy, hn-code tries these in order. Leave empty to skip.")
        .review_as("Backup models")
        .validate(|_, answer| match answer {
            Answer::Text(list) if list.split(',').any(|id| id.trim().contains(char::is_whitespace)) => {
                Err("Separate model ids with commas; an id has no spaces.".to_owned())
            }
            _ => Ok(()),
        }),
        Step::confirm("privacy", "Keep your prompts private?", Confirm::new(false))
            .help("Yes: only use providers that promise not to store or train on your prompts. This can limit which models are available.")
            .review_as("Private providers only"),
    ]
}

/// The comma-separated model ids of the backup step.
pub(in crate::commands::setup) fn fallback_ids(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Catalogue order for picking: real ids A to Z with tool-capable models first;
/// floating aliases such as `~vendor/model-latest` come last.
pub(in crate::commands::setup) fn sort(models: &mut [ModelView]) {
    models.sort_by_cached_key(|model| {
        (
            model.id.starts_with('~'),
            !model.supports(ModelParam::Tools),
            model.id.to_lowercase(),
        )
    });
}

/// The catalogue as list rows.
pub(in crate::commands::setup) fn rows(models: &[ModelView]) -> Vec<SearchRow> {
    models
        .iter()
        .map(|model| {
            let price = |price: client_state::view::PriceView| {
                price
                    .per_million()
                    .map_or_else(|| "?".to_owned(), format_usd)
            };
            let mut tags = Vec::new();
            if model.supports(ModelParam::Tools) {
                tags.push("tools");
            }
            if model.reasoning.is_some() {
                tags.push("reasoning");
            }
            SearchRow {
                key: model.id.clone(),
                cells: vec![
                    model.id.clone(),
                    model.context_length.map_or_else(String::new, context),
                    format!(
                        "{} / {}",
                        price(model.pricing.prompt),
                        price(model.pricing.completion)
                    ),
                    tags.join(", "),
                ],
            }
        })
        .collect()
}

/// `8k`, `128k`, `1M`.
pub(in crate::commands::setup) fn context(tokens: u32) -> String {
    if tokens >= 1_000_000 {
        let tenths = tokens / 100_000;
        if tenths.is_multiple_of(10) {
            format!("{}M", tenths / 10)
        } else {
            format!("{}.{}M", tenths / 10, tenths % 10)
        }
    } else {
        format!("{}k", tokens / 1_000)
    }
}

/// The thinking options a catalogue model supports.
pub(in crate::commands::setup) fn reasoning_items(
    support: &ReasoningSupportView,
) -> Vec<SelectItem> {
    let mut items = vec![SelectItem::new("default", "Let the model decide")];
    if support.mandatory != ReasoningRequirement::Mandatory {
        items.push(SelectItem::new("off", "No extra thinking").describe("Fastest and cheapest."));
    }
    for level in &support.efforts {
        items.push(effort_item(*level));
    }
    items
}

/// The thinking options offered for an OpenAI-compatible model. Ids do not say
/// whether a model thinks, so the step is always offered with the default first.
pub(in crate::commands::setup) fn openai_reasoning_items() -> Vec<SelectItem> {
    let mut items = vec![
        SelectItem::new("default", "Let the model decide"),
        SelectItem::new("off", "No extra thinking").describe("Fastest and cheapest."),
    ];
    items.extend(
        [
            ReasoningLevel::Minimal,
            ReasoningLevel::Low,
            ReasoningLevel::Medium,
            ReasoningLevel::High,
        ]
        .map(effort_item),
    );
    items
}

fn effort_item(level: ReasoningLevel) -> SelectItem {
    let (label, text) = match level {
        ReasoningLevel::Minimal => ("Minimal", "Barely any extra thinking."),
        ReasoningLevel::Low => ("Low", "A little thinking before answering."),
        ReasoningLevel::Medium => ("Medium", "A balance of speed and care."),
        ReasoningLevel::High => ("High", "Thinks hard; slower and costs more."),
        ReasoningLevel::XHigh => ("Very high", "Even more thinking."),
        ReasoningLevel::Max => ("Maximum", "As much as the model allows."),
        ReasoningLevel::Unknown(_) => ("Other", "A level this hn-code does not describe."),
    };
    SelectItem::new(level.wire_name(), label).describe(text)
}

/// The profile setting a thinking item stands for.
pub(in crate::commands::setup) fn reasoning_choice(key: &str) -> ReasoningChoice {
    match key {
        "off" => ReasoningChoice::Off,
        "minimal" => ReasoningChoice::Effort(ReasoningLevel::Minimal),
        "low" => ReasoningChoice::Effort(ReasoningLevel::Low),
        "medium" => ReasoningChoice::Effort(ReasoningLevel::Medium),
        "high" => ReasoningChoice::Effort(ReasoningLevel::High),
        "xhigh" => ReasoningChoice::Effort(ReasoningLevel::XHigh),
        "max" => ReasoningChoice::Effort(ReasoningLevel::Max),
        _ => ReasoningChoice::Default,
    }
}
