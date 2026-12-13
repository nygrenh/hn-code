//! Provider model catalogues and saved local-model checks (0x030B..0x030E).
use crate::prelude::*;

use id_base::ProfileId;
use serde::{Deserialize, Serialize};
use std::fmt;

use crate::secret::WriteOnlySecret;
use crate::types::{
    CatalogStale, Ext, LocalModelListStatus, ModalityCode, ModelParamCode, PageReset, PageToken,
    PriceKind, ProviderKindCode, ReasoningBudgetSupport, ReasoningLevel, ReasoningRequirement,
    RefreshCatalog, UnixMillis, ext_list,
};
use crate::validate::{BoundReason, bound, count, opt_text, range, text};

/// Checks a saved OpenAI-compatible profile's configured model against the endpoint.
/// The request carries no URL or key; lookup and authorization use the saved profile.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListLocalModels {
    /// Saved profile to inspect.
    pub profile_id: ProfileId,
}

impl Validate for ListLocalModels {
    fn validate(&self) -> Result<(), Error> {
        Ok(())
    }
}

/// Probes an unsaved OpenAI-compatible endpoint for its model list (0x030F).
#[derive(Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeLocalModels {
    /// Endpoint base URL, at most 512 bytes.
    pub base_url: String,
    /// Optional API key; never echoed or persisted.
    pub secret: Option<WriteOnlySecret>,
}

impl Validate for ProbeLocalModels {
    fn validate(&self) -> Result<(), Error> {
        text("base_url", &self.base_url, 1, 512)?;
        self.secret.validate()
    }
}

impl fmt::Debug for ProbeLocalModels {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProbeLocalModels")
            .field("base_url", &"<redacted>")
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// Models returned by an unsaved endpoint probe (0x0310).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbedLocalModels {
    /// Whether a list was returned or why it was unavailable.
    pub status: LocalModelListStatus,
    /// Models returned only when `status` is `LISTED`.
    pub models: Vec<LocalModelW>,
}

impl Validate for ProbedLocalModels {
    fn validate(&self) -> Result<(), Error> {
        count("models", self.models.len(), 0, usize::from(MAX_MODEL_PAGE))?;
        if self.status != LocalModelListStatus::LISTED && !self.models.is_empty() {
            return Err(bound("models", BoundReason::Malformed));
        }
        self.models.iter().try_for_each(Validate::validate)
    }
}

/// Result of a saved-profile local model check (0x030E).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalModels {
    /// Saved profile checked by the master.
    pub profile_id: ProfileId,
    /// Saved profile revision whose endpoint supplied this result.
    pub profile_revision: u32,
    /// Model id configured on the profile.
    pub configured_model: String,
    /// Whether a list was returned or why it was unavailable.
    pub status: LocalModelListStatus,
    /// Models returned only when `status` is `LISTED`.
    pub models: Vec<LocalModelW>,
}

impl Validate for LocalModels {
    fn validate(&self) -> Result<(), Error> {
        if self.profile_revision == 0 {
            return Err(bound("profile_revision", BoundReason::OutOfRange));
        }
        text("configured_model", &self.configured_model, 1, MAX_MODEL_ID)?;
        count("models", self.models.len(), 0, usize::from(MAX_MODEL_PAGE))?;
        if self.status != LocalModelListStatus::LISTED && !self.models.is_empty() {
            return Err(bound("models", BoundReason::Malformed));
        }
        self.models.iter().try_for_each(Validate::validate)
    }
}

/// One model reported by a local OpenAI-compatible endpoint.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalModelW {
    /// Endpoint model id.
    pub id: String,
    /// Context window in tokens, when the endpoint reports a positive value.
    pub context_window_tokens: Option<u32>,
}

impl Validate for LocalModelW {
    fn validate(&self) -> Result<(), Error> {
        text("models.id", &self.id, 1, MAX_MODEL_ID)?;
        if self.context_window_tokens == Some(0) {
            return Err(bound(
                "models.context_window_tokens",
                BoundReason::OutOfRange,
            ));
        }
        Ok(())
    }
}

/// Most models in one `ModelPage`: a maximal ASCII page fits one frame in both codecs.
pub const MAX_MODEL_PAGE: u16 = 40;
/// Most bytes of a catalogue model id or name.
pub const MAX_MODEL_ID: usize = 128;
/// Most bytes of a `ListModels` query.
pub const MAX_MODEL_QUERY: usize = 64;
/// Most required parameters in a `ListModels` filter.
pub const MAX_REQUIRED_PARAMS: usize = 8;
/// Most supported parameters listed per model.
pub const MAX_MODEL_PARAMS: usize = 32;
/// Most reasoning efforts listed per model.
pub const MAX_MODEL_EFFORTS: usize = 8;
/// Most input modalities listed per model.
pub const MAX_MODEL_MODALITIES: usize = 8;
/// Most body bytes summed over one model's `ext` list.
pub const MAX_MODEL_EXT_BYTES: usize = 64;
/// Most entries in one model's `ext` list.
pub const MAX_MODEL_EXT_ENTRIES: usize = 4;
const DATE_LEN: usize = 10;

/// Lists one page of a provider's model catalogue (0x030B).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListModels {
    /// Provider whose catalogue is read.
    pub provider_kind: ProviderKindCode,
    /// Case-insensitive substring of id or name, 1..64 bytes.
    pub query: Option<String>,
    /// Parameters every listed model supports, at most 8.
    pub require: Vec<ModelParamCode>,
    /// Cache policy.
    pub refresh: RefreshCatalog,
    /// Continuation token.
    pub after: Option<PageToken>,
    /// Page size, 1..=`MAX_MODEL_PAGE`.
    pub limit: u16,
}

impl Validate for ListModels {
    fn validate(&self) -> Result<(), Error> {
        opt_text("query", self.query.as_deref(), 1, MAX_MODEL_QUERY)?;
        count("require", self.require.len(), 0, MAX_REQUIRED_PARAMS)?;
        self.after.validate()?;
        range("limit", self.limit, 1, MAX_MODEL_PAGE)
    }
}

/// One page of catalogue models in upstream order (0x030C).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelPage {
    /// At most `MAX_MODEL_PAGE` models.
    pub models: Vec<ModelInfoW>,
    /// Continuation token; `None` on the last page.
    pub next: Option<PageToken>,
    /// Matching models over all pages.
    pub total: u32,
    /// Catalogue snapshot generation the page was cut from.
    pub generation: u64,
    /// When the snapshot was fetched.
    pub fetched_at_ms: UnixMillis,
    /// Whether the last refresh failed.
    pub stale: CatalogStale,
    /// Whether paging restarted because `after` named an older generation.
    pub reset: PageReset,
    /// Extensions.
    pub ext: Vec<Ext>,
}

impl Validate for ModelPage {
    fn validate(&self) -> Result<(), Error> {
        count("models", self.models.len(), 0, usize::from(MAX_MODEL_PAGE))?;
        self.models.iter().try_for_each(Validate::validate)?;
        self.next.validate()?;
        ext_list(&self.ext)
    }
}

/// A catalogue price in pico-USD per unit.
///
/// `pico_usd` is 0 for `FREE` and `DYNAMIC` and at least 1 for `FIXED`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PriceW {
    /// Price kind.
    pub kind: PriceKind,
    /// Amount for `FIXED`.
    pub pico_usd: u64,
}

impl PriceW {
    fn check(&self, field: &'static str) -> Result<(), Error> {
        let valid = match self.kind {
            PriceKind::FREE | PriceKind::DYNAMIC => self.pico_usd == 0,
            PriceKind::FIXED => self.pico_usd > 0,
            _ => true,
        };
        if valid {
            Ok(())
        } else {
            Err(bound(field, BoundReason::Malformed))
        }
    }
}

/// Reasoning support of a catalogue model.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReasoningSupportW {
    /// Whether reasoning cannot be turned off.
    pub mandatory: ReasoningRequirement,
    /// Supported efforts, at most 8.
    pub efforts: Vec<ReasoningLevel>,
    /// Whether a token budget is accepted.
    pub budget: ReasoningBudgetSupport,
}

/// One catalogue model.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelInfoW {
    /// Routable model id, 1..128 bytes.
    pub id: String,
    /// Display name, at most 128 bytes.
    pub name: String,
    /// Context window in tokens.
    pub context_length: Option<u32>,
    /// Largest completion of the top provider.
    pub max_completion_tokens: Option<u32>,
    /// Price per prompt token.
    pub prompt_pico_usd: PriceW,
    /// Price per completion token.
    pub completion_pico_usd: PriceW,
    /// Price per cached prompt token read.
    pub cache_read_pico_usd: Option<PriceW>,
    /// Price per cached prompt token written.
    pub cache_write_pico_usd: Option<PriceW>,
    /// Price per internal reasoning token.
    pub reasoning_pico_usd: Option<PriceW>,
    /// Price per request.
    pub request_pico_usd: Option<PriceW>,
    /// Supported request parameters, at most 32.
    pub params: Vec<ModelParamCode>,
    /// Reasoning support; `None` if not described.
    pub reasoning: Option<ReasoningSupportW>,
    /// Input modalities, at most 8.
    pub input: Vec<ModalityCode>,
    /// Expiry date, `YYYY-MM-DD`.
    pub expires_on: Option<String>,
    /// Extensions, capped by `MAX_MODEL_EXT_ENTRIES` and `MAX_MODEL_EXT_BYTES`.
    pub ext: Vec<Ext>,
}

impl Validate for ModelInfoW {
    fn validate(&self) -> Result<(), Error> {
        text("models.id", &self.id, 1, MAX_MODEL_ID)?;
        text("models.name", &self.name, 0, MAX_MODEL_ID)?;
        self.prompt_pico_usd.check("models.prompt_pico_usd")?;
        self.completion_pico_usd
            .check("models.completion_pico_usd")?;
        let optional = [
            (self.cache_read_pico_usd, "models.cache_read_pico_usd"),
            (self.cache_write_pico_usd, "models.cache_write_pico_usd"),
            (self.reasoning_pico_usd, "models.reasoning_pico_usd"),
            (self.request_pico_usd, "models.request_pico_usd"),
        ];
        for (price, field) in optional {
            price.map_or(Ok(()), |price| price.check(field))?;
        }
        count("models.params", self.params.len(), 0, MAX_MODEL_PARAMS)?;
        if let Some(reasoning) = &self.reasoning {
            count(
                "models.reasoning.efforts",
                reasoning.efforts.len(),
                0,
                MAX_MODEL_EFFORTS,
            )?;
        }
        count("models.input", self.input.len(), 0, MAX_MODEL_MODALITIES)?;
        if let Some(date) = &self.expires_on {
            civil_date("models.expires_on", date)?;
        }
        model_ext(&self.ext)
    }
}

/// `YYYY-MM-DD` shape; calendar validity is the receiver's concern.
fn civil_date(field: &'static str, value: &str) -> Result<(), Error> {
    text(field, value, DATE_LEN, DATE_LEN)?;
    let shaped = value.bytes().enumerate().all(|(index, byte)| match index {
        4 | 7 => byte == b'-',
        _ => byte.is_ascii_digit(),
    });
    if shaped {
        Ok(())
    } else {
        Err(bound(field, BoundReason::Malformed))
    }
}

/// A per-model `ext` list, capped tighter than the shared one so a full page fits.
fn model_ext(items: &[Ext]) -> Result<(), Error> {
    count("models.ext", items.len(), 0, MAX_MODEL_EXT_ENTRIES)?;
    let total: usize = items.iter().map(|item| item.body.len()).sum();
    if total > MAX_MODEL_EXT_BYTES {
        return Err(bound("models.ext", BoundReason::TooLong));
    }
    Ok(())
}

wire_body! {
    ListModels => LIST_MODELS,
    ModelPage => MODEL_PAGE,
    ListLocalModels => LIST_LOCAL_MODELS,
    LocalModels => LOCAL_MODELS,
    ProbeLocalModels => PROBE_LOCAL_MODELS,
    ProbedLocalModels => PROBED_LOCAL_MODELS,
}
