//! `hn-code profiles …` and `hn-code models …` arguments.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use clap::{Args, Subcommand};
use client_state::view::CostView;

pub(crate) use values::{
    PartitionArg, ProviderArg, QuantizationArg, ReasoningArg, SortArg, usd_per_mtok,
};

mod values;

#[derive(Debug, Subcommand)]
pub(crate) enum ProfilesCommand {
    /// Interactively choose a provider and model, and securely enter an API key.
    Setup,
    /// Add a model profile. The API key is read from stdin without echo.
    Add(ProfilesAdd),
    /// Edit a model profile; flags not given keep their value.
    Update(ProfilesUpdate),
    /// List model profiles.
    Ls,
    /// Check models exposed by a saved profile's endpoint.
    Check(ProfilesCheck),
}

#[derive(Debug, Args)]
pub(crate) struct ProfilesCheck {
    /// Profile name or id.
    pub(crate) profile: String,
}

#[derive(Debug, Args)]
pub(crate) struct ProfilesAdd {
    /// Profile name.
    pub(crate) name: String,
    /// Provider kind.
    #[arg(long, value_enum)]
    pub(crate) provider: ProviderArg,
    /// Model id.
    #[arg(long)]
    pub(crate) model: String,
    /// Custom provider base URL.
    #[arg(long)]
    pub(crate) base_url: Option<String>,
    #[command(flatten)]
    pub(crate) params: ParamArgs,
    #[command(flatten)]
    pub(crate) routing: RoutingArgs,
    /// Store no API key (for providers that need none).
    #[arg(long)]
    pub(crate) no_secret: bool,
}

#[derive(Debug, Args)]
pub(crate) struct ProfilesUpdate {
    /// The profile, by name or id.
    pub(crate) profile: String,
    /// Replace the API key; the new key is read from stdin without echo.
    #[arg(long)]
    pub(crate) set_key: bool,
    /// New name.
    #[arg(long)]
    pub(crate) name: Option<String>,
    /// New model id.
    #[arg(long)]
    pub(crate) model: Option<String>,
    /// New custom provider base URL.
    #[arg(long, conflicts_with = "clear_base_url")]
    pub(crate) base_url: Option<String>,
    /// Use the provider's default base URL.
    #[arg(long)]
    pub(crate) clear_base_url: bool,
    #[command(flatten)]
    pub(crate) params: ParamArgs,
    /// Reset every OpenRouter routing setting before applying the routing flags.
    #[arg(long)]
    pub(crate) clear_routing: bool,
    #[command(flatten)]
    pub(crate) routing: RoutingArgs,
}

impl ProfilesUpdate {
    /// Whether any flag edits the profile itself rather than only its key.
    pub(crate) const fn changes_fields(&self) -> bool {
        self.name.is_some()
            || self.model.is_some()
            || self.base_url.is_some()
            || self.clear_base_url
            || self.clear_routing
            || self.params.any()
            || self.routing.any()
    }
}

/// Model parameters; each flag left out keeps the current (or default) value.
#[derive(Debug, Default, Args)]
pub(crate) struct ParamArgs {
    /// Context window in tokens.
    #[arg(long, value_name = "TOKENS")]
    pub(crate) context_window: Option<u32>,
    /// Output token cap.
    #[arg(long)]
    pub(crate) max_output_tokens: Option<u32>,
    /// Temperature × 1000.
    #[arg(long)]
    pub(crate) temperature_milli: Option<u16>,
    /// Reasoning effort, `off`, or `default` for the provider's choice.
    #[arg(long, value_enum)]
    pub(crate) reasoning: Option<ReasoningArg>,
    /// Reasoning token budget instead of an effort.
    #[arg(
        long,
        value_name = "TOKENS",
        conflicts_with = "reasoning",
        value_parser = clap::value_parser!(u32).range(1..)
    )]
    pub(crate) reasoning_budget: Option<u32>,
    /// Do not return reasoning text.
    #[arg(long)]
    pub(crate) hide_reasoning: bool,
    /// Return reasoning text again.
    #[arg(long, conflicts_with = "hide_reasoning")]
    pub(crate) show_reasoning: bool,
}

impl ParamArgs {
    /// Whether any parameter flag was given.
    pub(crate) const fn any(&self) -> bool {
        self.context_window.is_some()
            || self.max_output_tokens.is_some()
            || self.temperature_milli.is_some()
            || self.reasoning.is_some()
            || self.reasoning_budget.is_some()
            || self.hide_reasoning
            || self.show_reasoning
    }
}

/// OpenRouter routing; only for `--provider openrouter` profiles.
#[derive(Debug, Default, Args)]
pub(crate) struct RoutingArgs {
    /// Fallback model, tried in the order given.
    #[arg(long = "fallback", value_name = "MODEL")]
    pub(crate) fallbacks: Vec<String>,
    /// Preferred upstream provider, tried in the order given.
    #[arg(long, value_name = "SLUG")]
    pub(crate) provider_order: Vec<String>,
    /// Allow only this upstream provider.
    #[arg(long, value_name = "SLUG")]
    pub(crate) only: Vec<String>,
    /// Never use this upstream provider.
    #[arg(long, value_name = "SLUG")]
    pub(crate) ignore: Vec<String>,
    /// Do not fall back to other providers when the preferred ones fail.
    #[arg(long)]
    pub(crate) no_fallbacks: bool,
    /// Use only providers that support every request parameter.
    #[arg(long)]
    pub(crate) require_parameters: bool,
    /// Exclude providers that store or train on prompts.
    #[arg(long)]
    pub(crate) deny_data_collection: bool,
    /// Use only zero-data-retention endpoints.
    #[arg(long)]
    pub(crate) zdr: bool,
    /// Allowed quantization.
    #[arg(long, value_enum)]
    pub(crate) quantization: Vec<QuantizationArg>,
    /// Sort providers by this key.
    #[arg(long, value_enum)]
    pub(crate) sort: Option<SortArg>,
    /// Sort partition; needs a sort.
    #[arg(long, value_enum)]
    pub(crate) sort_partition: Option<PartitionArg>,
    /// Most to pay per million prompt tokens, in USD.
    #[arg(long, value_name = "USD_PER_MTOK", value_parser = usd_per_mtok)]
    pub(crate) max_prompt_price: Option<CostView>,
    /// Most to pay per million completion tokens, in USD.
    #[arg(long, value_name = "USD_PER_MTOK", value_parser = usd_per_mtok)]
    pub(crate) max_completion_price: Option<CostView>,
}

impl RoutingArgs {
    /// Whether any routing flag was given.
    pub(crate) const fn any(&self) -> bool {
        !self.fallbacks.is_empty()
            || !self.provider_order.is_empty()
            || !self.only.is_empty()
            || !self.ignore.is_empty()
            || self.no_fallbacks
            || self.require_parameters
            || self.deny_data_collection
            || self.zdr
            || !self.quantization.is_empty()
            || self.sort.is_some()
            || self.sort_partition.is_some()
            || self.max_prompt_price.is_some()
            || self.max_completion_price.is_some()
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum ModelsCommand {
    /// List a provider's model catalogue, as cached by the master.
    Ls(ModelsLs),
}

#[derive(Debug, Args)]
pub(crate) struct ModelsLs {
    /// Provider whose catalogue is listed.
    #[arg(long, value_enum, default_value = "openrouter")]
    pub(crate) provider: ProviderArg,
    /// Only models whose id or name contains this text.
    #[arg(long)]
    pub(crate) query: Option<String>,
    /// Only models that support tool calls.
    #[arg(long)]
    pub(crate) tools: bool,
    /// Only models that support reasoning.
    #[arg(long)]
    pub(crate) reasoning: bool,
    /// Fetch the catalogue again first.
    #[arg(long)]
    pub(crate) refresh: bool,
    /// Models to list, 1 to 1000.
    #[arg(long, default_value = "50", value_parser = clap::value_parser!(u16).range(1..=1000))]
    pub(crate) limit: u16,
}
