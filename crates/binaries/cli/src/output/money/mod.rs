//! Usage, cost and catalogue output. JSON amounts are exact decimal strings;
//! text uses the shared `format_usd` rounding.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::view::{
    CostView, ModelPageView, ModelView, PriceView, SessionView, TurnView, UsageView, format_usd,
};
use serde_json::{Map, Value, json};

/// Decimal places of one pico-USD.
const PICO_DIGITS: u32 = 12;
/// Decimal places of pico-USD per token read as USD per million tokens.
const PER_MTOK_DIGITS: u32 = 6;

/// `value / 10^places` exactly, without trailing zeros: `0.0042`, `12`, `0`.
fn decimal(value: u64, places: u32) -> String {
    let scale = 10_u64.pow(places);
    let whole = value / scale;
    let fraction = value % scale;
    if fraction == 0 {
        return whole.to_string();
    }
    let width = places as usize;
    let digits = format!("{fraction:0width$}");
    format!("{whole}.{}", digits.trim_end_matches('0'))
}

/// An amount as an exact USD decimal string.
pub(crate) fn usd(cost: CostView) -> String {
    decimal(cost.pico(), PICO_DIGITS)
}

/// A per-token price as exact USD per million tokens; `"dynamic"` when the
/// router decides, `null` for an unknown price kind.
pub(crate) fn per_mtok(price: PriceView) -> Value {
    match price {
        PriceView::Free => json!("0"),
        PriceView::Fixed(cost) => json!(decimal(cost.pico(), PER_MTOK_DIGITS)),
        PriceView::Dynamic => json!("dynamic"),
        PriceView::Unknown(_) => Value::Null,
    }
}

/// A per-token price cap as exact USD per million tokens.
pub(crate) fn cap_per_mtok(cap: Option<CostView>) -> Value {
    cap.map_or(Value::Null, |cost| {
        json!(decimal(cost.pico(), PER_MTOK_DIGITS))
    })
}

/// `$1.25` per million tokens for text, or `dynamic`/`?`.
fn per_mtok_text(price: PriceView) -> String {
    match price {
        PriceView::Dynamic => String::from("dynamic"),
        PriceView::Unknown(_) => String::from("?"),
        price @ (PriceView::Free | PriceView::Fixed(_)) => price
            .per_million()
            .map_or_else(|| String::from("?"), format_usd),
    }
}

/// Usage fields of a finished turn's JSON record. `served_model` is set only
/// when a round was served by another model than the requested one.
pub(crate) fn usage_fields(turn: &TurnView) -> Map<String, Value> {
    let served = turn.served_model().filter(|served| *served != turn.model);
    let mut fields = usage(turn.usage);
    fields.insert(String::from("served_model"), json!(served));
    fields
}

/// What every response and every summary of the session cost together, in US dollars.
pub(crate) fn session_cost(view: &SessionView) -> Value {
    json!(view.total_usage().cost.map(usd))
}

/// Tokens and cost, as a turn or a summary reports them.
pub(super) fn usage(usage: UsageView) -> Map<String, Value> {
    let UsageView {
        input,
        output,
        reasoning,
        cache_read,
        cache_write,
        cost,
        upstream_cost,
    } = usage;
    let mut fields = Map::new();
    fields.insert(String::from("input_tokens"), json!(input));
    fields.insert(String::from("output_tokens"), json!(output));
    fields.insert(String::from("reasoning_tokens"), json!(reasoning));
    fields.insert(String::from("cache_read_tokens"), json!(cache_read));
    fields.insert(String::from("cache_write_tokens"), json!(cache_write));
    fields.insert(String::from("cost_usd"), json!(cost.map(usd)));
    fields.insert(
        String::from("upstream_cost_usd"),
        json!(upstream_cost.map(usd)),
    );
    fields
}

pub(crate) fn model(model: &ModelView) -> Value {
    json!({
        "id": model.id,
        "name": model.name,
        "context_length": model.context_length,
        "max_completion_tokens": model.max_completion_tokens,
        "prompt_usd_per_mtok": per_mtok(model.pricing.prompt),
        "completion_usd_per_mtok": per_mtok(model.pricing.completion),
        "cache_read_usd_per_mtok": model.pricing.cache_read.map(per_mtok),
        "params": model.params.iter().map(|code| code.wire_name()).collect::<Vec<_>>(),
        "reasoning": model.reasoning.as_ref().map(|support| json!({
            "mandatory": support.mandatory.wire_name(),
            "efforts": support.efforts.iter().map(|code| code.wire_name()).collect::<Vec<_>>(),
            "budget": support.budget.wire_name(),
        })),
        "input": model.input.iter().map(|code| code.wire_name()).collect::<Vec<_>>(),
        "expires_on": model.expires_on.map(|date| date.to_string()),
    })
}

/// The catalogue listing: models plus the page facts of the last page read.
pub(crate) fn model_list(models: &[ModelView], last: &ModelPageView) -> Value {
    json!({
        "models": models.iter().map(model).collect::<Vec<_>>(),
        "total": last.total,
        "generation": last.generation,
        "fetched_at": last.fetched_at.to_string(),
        "freshness": last.freshness.wire_name(),
    })
}

/// `id  200k ctx  in $1.25  out $10.00` per million tokens.
pub(crate) fn model_text(model: &ModelView) -> String {
    let context = model.context_length.map_or_else(
        || String::from("? ctx"),
        |tokens| format!("{}k ctx", tokens / 1_000),
    );
    format!(
        "{}  {context}  in {}  out {}",
        model.id,
        per_mtok_text(model.pricing.prompt),
        per_mtok_text(model.pricing.completion),
    )
}
