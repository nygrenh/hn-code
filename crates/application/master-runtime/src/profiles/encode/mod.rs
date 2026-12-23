//! Fixed encodings of profile settings for command digests: tagged, length-prefixed,
//! in declaration order, so different settings never share an encoding.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use catalog::{
    DataCollection, FallbackPolicy, OpenRouterSettings, ParameterPolicy, ProfileParams,
    ProviderSettings, ReasoningConfig, ReasoningVisibility, RetentionPolicy,
};

/// Encodes optional model parameters.
pub(super) fn params(params: &ProfileParams) -> Vec<u8> {
    let mut out = Encoder::default();
    out.option(
        params
            .max_output_tokens
            .map(|tokens| u64::from(tokens.get())),
    );
    match params.context_window {
        None => out.tag(0),
        Some(window) => {
            out.tag(1);
            out.number(u64::from(window.tokens.get()));
            out.text(window.source.as_str());
        }
    }
    out.option(params.temperature_milli.map(|milli| u64::from(milli.get())));
    match params.reasoning {
        ReasoningConfig::Default => out.tag(0),
        ReasoningConfig::Off => out.tag(1),
        ReasoningConfig::Effort(effort) => {
            out.tag(2);
            out.text(effort.as_str());
        }
        ReasoningConfig::Budget(tokens) => {
            out.tag(3);
            out.number(u64::from(tokens.get()));
        }
    }
    out.tag(match params.reasoning_visibility {
        ReasoningVisibility::Shown => 0,
        ReasoningVisibility::Hidden => 1,
    });
    out.0
}

/// Encodes a provider kind with its settings.
pub(super) fn provider(provider: &ProviderSettings) -> Vec<u8> {
    let mut out = Encoder::default();
    out.text(provider.kind().as_str());
    if let ProviderSettings::OpenRouter(settings) = provider {
        openrouter(&mut out, settings);
    }
    out.0
}

fn openrouter(out: &mut Encoder, settings: &OpenRouterSettings) {
    let fallbacks = settings.fallback_models().as_slice();
    out.list(fallbacks.iter().map(|model| model.as_str()));
    let routing = settings.routing().parts();
    for slugs in [&routing.order, &routing.only, &routing.ignore] {
        out.list(slugs.iter().map(|slug| slug.as_str()));
    }
    out.tag(match routing.allow_fallbacks {
        FallbackPolicy::Default => 0,
        FallbackPolicy::Allow => 1,
        FallbackPolicy::Deny => 2,
    });
    out.tag(match routing.require_parameters {
        ParameterPolicy::Default => 0,
        ParameterPolicy::Require => 1,
    });
    out.tag(match routing.data_collection {
        DataCollection::Default => 0,
        DataCollection::Allow => 1,
        DataCollection::Deny => 2,
    });
    out.tag(match routing.zdr {
        RetentionPolicy::Default => 0,
        RetentionPolicy::ZeroRetentionOnly => 1,
    });
    out.list(
        routing
            .quantizations
            .iter()
            .map(|quantization| quantization.as_str()),
    );
    match routing.sort {
        None => out.tag(0),
        Some(sort) => {
            out.tag(1);
            out.text(sort.by.as_str());
            out.text(sort.partition.as_str());
        }
    }
    match routing.max_price {
        None => out.tag(0),
        Some(price) => {
            out.tag(1);
            out.option(price.prompt().map(|amount| amount.as_pico()));
            out.option(price.completion().map(|amount| amount.as_pico()));
        }
    }
    out.option(
        routing
            .preferred_min_throughput
            .map(|throughput| u64::from(throughput.get())),
    );
    out.option(
        routing
            .preferred_max_latency
            .map(|latency| u64::from(latency.get())),
    );
}

#[derive(Default)]
struct Encoder(Vec<u8>);

impl Encoder {
    fn tag(&mut self, tag: u8) {
        self.0.push(tag);
    }

    fn number(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_be_bytes());
    }

    fn option(&mut self, value: Option<u64>) {
        match value {
            None => self.tag(0),
            Some(value) => {
                self.tag(1);
                self.number(value);
            }
        }
    }

    fn text(&mut self, text: &str) {
        self.number(text.len() as u64);
        self.0.extend_from_slice(text.as_bytes());
    }

    fn list<'a>(&mut self, items: impl ExactSizeIterator<Item = &'a str>) {
        self.number(items.len() as u64);
        items.for_each(|item| self.text(item));
    }
}
