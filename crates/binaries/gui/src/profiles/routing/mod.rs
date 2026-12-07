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
    pub(crate) fn to_view(&self, model: &str) -> Result<OpenRouterView, &'static str> {
        let fallback_models = list(&self.fallbacks);
        let unique = fallback_models.iter().collect::<HashSet<_>>().len() == fallback_models.len();
        if !unique || fallback_models.iter().any(|m| m == model) {
            return Err("Fallback models must differ from each other and from the main model");
        }
        let only = slugs(
            &self.only,
            "List each allowed provider once, by its short name",
        )?;
        let ignore = slugs(
            &self.ignore,
            "List each blocked provider once, by its short name",
        )?;
        if only.iter().any(|slug| ignore.contains(slug)) {
            return Err("A provider cannot be both allowed and ignored");
        }
        let mut quantizations = Vec::new();
        for name in list(&self.quantizations) {
            let q = quantization(&name)
                .ok_or("That precision is not known; use names like fp8 or bf16")?;
            if quantizations.contains(&q) {
                return Err("List each precision once");
            }
            quantizations.push(q);
        }
        Ok(OpenRouterView {
            fallback_models,
            order: slugs(
                &self.order,
                "List each preferred provider once, by its short name",
            )?,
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
            max_prompt_price: price(
                &self.max_prompt,
                "Enter the prompt price limit in dollars per million tokens",
            )?,
            max_completion_price: price(
                &self.max_completion,
                "Enter the answer price limit in dollars per million tokens",
            )?,
            min_throughput_tps: positive(
                &self.min_throughput,
                "Minimum speed must be a whole number of tokens per second",
            )?,
            max_latency_ms: positive(
                &self.max_latency,
                "Maximum delay must be a whole number of milliseconds",
            )?,
        })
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
