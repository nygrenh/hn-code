//! OpenRouter routing as typed in the form: model fallbacks, provider
//! preferences and price caps.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::HashSet;

use client_state::view::{
    CostView, DataCollection, FallbackPolicy, OpenRouterView, ParameterPolicy, Quantization,
    Retention,
};
use parse::{joined, list, positive, price, quantization, slugs};

pub(crate) use choices::{PartitionChoice, SortChoice, Tri};
pub(crate) use price::{parse_per_mtok, per_mtok_text};

mod choices;
mod parse;
mod price;

/// Routing edits.
#[derive(Clone, Debug)]
pub(crate) enum RoutingMsg {
    Order(String),
    Only(String),
    Ignore(String),
    AllowFallbacks(Tri),
    RequireParameters(bool),
    DataCollection(Tri),
    Zdr(bool),
    Quantizations(String),
    Sort(SortChoice),
    Partition(PartitionChoice),
    MaxPrompt(String),
    MaxCompletion(String),
    MinThroughput(String),
    MaxLatency(String),
}

/// Routing as typed; lists are comma-separated, blanks mean OpenRouter's default.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct RoutingDraft {
    pub(crate) fallbacks: String,
    pub(crate) order: String,
    pub(crate) only: String,
    pub(crate) ignore: String,
    pub(crate) allow_fallbacks: Tri,
    pub(crate) require_parameters: bool,
    pub(crate) data_collection: Tri,
    pub(crate) zdr: bool,
    pub(crate) quantizations: String,
    pub(crate) sort: SortChoice,
    pub(crate) partition: PartitionChoice,
    pub(crate) max_prompt: String,
    pub(crate) max_completion: String,
    pub(crate) min_throughput: String,
    pub(crate) max_latency: String,
}

impl RoutingDraft {
    /// Applies an edit.
    pub(crate) fn apply(&mut self, message: RoutingMsg) {
        match message {
            RoutingMsg::Order(text) => self.order = text,
            RoutingMsg::Only(text) => self.only = text,
            RoutingMsg::Ignore(text) => self.ignore = text,
            RoutingMsg::AllowFallbacks(tri) => self.allow_fallbacks = tri,
            RoutingMsg::RequireParameters(on) => self.require_parameters = on,
            RoutingMsg::DataCollection(tri) => self.data_collection = tri,
            RoutingMsg::Zdr(on) => self.zdr = on,
            RoutingMsg::Quantizations(text) => self.quantizations = text,
            RoutingMsg::Sort(choice) => {
                self.sort = choice;
                if choice.0.is_none() {
                    self.partition = PartitionChoice(None);
                }
            }
            RoutingMsg::Partition(choice) => self.partition = choice,
            RoutingMsg::MaxPrompt(text) => self.max_prompt = text,
            RoutingMsg::MaxCompletion(text) => self.max_completion = text,
            RoutingMsg::MinThroughput(text) => self.min_throughput = text,
            RoutingMsg::MaxLatency(text) => self.max_latency = text,
        }
    }

    /// Appends a fallback model unless it is listed already.
    pub(crate) fn add_fallback(&mut self, id: &str) {
        let mut models = list(&self.fallbacks);
        if !models.iter().any(|m| m == id) {
            models.push(id.to_owned());
        }
        self.fallbacks = joined(&models);
    }

    /// The fallback models, in order.
    pub(crate) fn fallback_models(&self) -> Vec<String> {
        list(&self.fallbacks)
    }

    /// Drops a fallback model.
    pub(crate) fn remove_fallback(&mut self, id: &str) {
        let mut models = list(&self.fallbacks);
        models.retain(|m| m != id);
        self.fallbacks = joined(&models);
    }

    /// Whether any setting beyond fallbacks and the simple choices is set.
    pub(crate) fn has_advanced(&self) -> bool {
        let plain = Self {
            fallbacks: self.fallbacks.clone(),
            sort: self.sort,
            data_collection: self.data_collection,
            ..Self::default()
        };
        *self != plain
    }

    /// The settings to send with primary model `model`, or why they cannot be sent.
    pub(super) fn to_view(
        &self,
        model: &str,
        baseline: Option<(&Self, &OpenRouterView)>,
    ) -> Result<OpenRouterView, RoutingIssue> {
        let fallback_models = list(&self.fallbacks);
        let unique = fallback_models.iter().collect::<HashSet<_>>().len() == fallback_models.len();
        if !unique || fallback_models.iter().any(|m| m == model) {
            return Err(RoutingIssue::FallbackModels);
        }
        let only = slugs(&self.only, RoutingIssue::AllowedProviders)?;
        let ignore = slugs(&self.ignore, RoutingIssue::BlockedProviders)?;
        if only.iter().any(|slug| ignore.contains(slug)) {
            return Err(RoutingIssue::ConflictingProviders);
        }
        let quantizations = if let Some((before, original)) = baseline
            && self.quantizations == before.quantizations
        {
            original.quantizations.clone()
        } else {
            let mut values = Vec::new();
            for name in list(&self.quantizations) {
                let value = quantization(&name).ok_or(RoutingIssue::UnknownPrecision)?;
                if values.contains(&value) {
                    return Err(RoutingIssue::RepeatedPrecision);
                }
                values.push(value);
            }
            values
        };
        let mut routing = OpenRouterView {
            fallback_models,
            order: slugs(&self.order, RoutingIssue::PreferredProviders)?,
            only,
            ignore,
            allow_fallbacks: match self.allow_fallbacks {
                Tri::Default => None,
                Tri::Allow => Some(FallbackPolicy::Allow),
                Tri::Deny => Some(FallbackPolicy::Deny),
            },
            require_parameters: self.require_parameters.then_some(ParameterPolicy::Require),
            data_collection: match self.data_collection {
                Tri::Default => None,
                Tri::Allow => Some(DataCollection::Allow),
                Tri::Deny => Some(DataCollection::Deny),
            },
            zdr: self.zdr.then_some(Retention::ZeroRetentionOnly),
            quantizations,
            sort: self.sort.0,
            sort_partition: self.sort.0.and(self.partition.0),
            max_prompt_price: price(&self.max_prompt, RoutingIssue::PromptPrice)?,
            max_completion_price: price(&self.max_completion, RoutingIssue::AnswerPrice)?,
            min_throughput_tps: positive(&self.min_throughput, RoutingIssue::MinThroughput)?,
            max_latency_ms: positive(&self.max_latency, RoutingIssue::MaxLatency)?,
        };
        if let Some((before, original)) = baseline {
            if self.allow_fallbacks == before.allow_fallbacks {
                routing.allow_fallbacks = original.allow_fallbacks;
            }
            if self.require_parameters == before.require_parameters {
                routing.require_parameters = original.require_parameters;
            }
            if self.data_collection == before.data_collection {
                routing.data_collection = original.data_collection;
            }
            if self.zdr == before.zdr {
                routing.zdr = original.zdr;
            }
        }
        Ok(routing)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RoutingIssue {
    FallbackModels,
    AllowedProviders,
    BlockedProviders,
    ConflictingProviders,
    UnknownPrecision,
    RepeatedPrecision,
    PreferredProviders,
    PromptPrice,
    AnswerPrice,
    MinThroughput,
    MaxLatency,
}

impl RoutingIssue {
    pub(crate) const fn text(self) -> &'static str {
        match self {
            Self::FallbackModels => {
                "Fallback models must differ from each other and from the main model"
            }
            Self::AllowedProviders => "List each allowed provider once, by its short name",
            Self::BlockedProviders => "List each blocked provider once, by its short name",
            Self::ConflictingProviders => "A provider cannot be both allowed and ignored",
            Self::UnknownPrecision => "That precision is not known; use names like fp8 or bf16",
            Self::RepeatedPrecision => "List each precision once",
            Self::PreferredProviders => "List each preferred provider once, by its short name",
            Self::PromptPrice => "Enter the prompt price limit in dollars per million tokens",
            Self::AnswerPrice => "Enter the answer price limit in dollars per million tokens",
            Self::MinThroughput => "Minimum speed must be a whole number of tokens per second",
            Self::MaxLatency => "Maximum delay must be a whole number of milliseconds",
        }
    }
}

impl From<&OpenRouterView> for RoutingDraft {
    fn from(view: &OpenRouterView) -> Self {
        let number = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
        let price = |c: Option<CostView>| c.map(per_mtok_text).unwrap_or_default();
        Self {
            fallbacks: joined(&view.fallback_models),
            order: joined(&view.order),
            only: joined(&view.only),
            ignore: joined(&view.ignore),
            allow_fallbacks: match view.allow_fallbacks {
                Some(FallbackPolicy::Allow) => Tri::Allow,
                Some(FallbackPolicy::Deny) => Tri::Deny,
                _ => Tri::Default,
            },
            require_parameters: view.require_parameters == Some(ParameterPolicy::Require),
            data_collection: match view.data_collection {
                Some(DataCollection::Allow) => Tri::Allow,
                Some(DataCollection::Deny) => Tri::Deny,
                _ => Tri::Default,
            },
            zdr: view.zdr == Some(Retention::ZeroRetentionOnly),
            quantizations: view
                .quantizations
                .iter()
                .map(|q| {
                    client_present::quantization(*q)
                        .headline
                        .to_ascii_lowercase()
                })
                .collect::<Vec<_>>()
                .join(", "),
            sort: SortChoice(view.sort),
            partition: PartitionChoice(view.sort_partition),
            max_prompt: price(view.max_prompt_price),
            max_completion: price(view.max_completion_price),
            min_throughput: number(view.min_throughput_tps),
            max_latency: number(view.max_latency_ms),
        }
    }
}
