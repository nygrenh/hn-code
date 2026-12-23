//! A provider's model catalogue, read page by page from the master's cache.
use crate::prelude::*;

use time_base::Timestamp;

use super::catalog::ContextWindow;
use super::codes::{
    CatalogFreshness, LocalModelListStatus, Modality, ModelParam, PageReset, ProviderKind,
    ReasoningBudgetSupport, ReasoningLevel, ReasoningRequirement, WindowSource,
};
use super::intent::PageCursor;
use super::money::PriceView;

/// Most models one [`ModelsQuery`] may ask for.
pub const MAX_MODEL_PAGE: u16 = protocol::MAX_MODEL_PAGE;

/// Whether a catalogue read may answer from the master's cache.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum CatalogRefresh {
    /// The cached catalogue, fetched when missing or expired.
    #[default]
    Cached,
    /// Fetch again first; the master throttles refreshes.
    Refresh,
}

/// Which catalogue models to list.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ModelsQuery {
    /// Provider whose catalogue is read.
    pub provider: ProviderKind,
    /// Case-insensitive substring of id or name, 1..64 bytes.
    pub text: Option<String>,
    /// Parameters every listed model supports, at most 8.
    pub require: Vec<ModelParam>,
    /// Cache policy.
    pub refresh: CatalogRefresh,
    /// Continuation of an earlier page.
    pub after: Option<PageCursor>,
    /// Page size, 1..=[`MAX_MODEL_PAGE`].
    pub limit: u16,
}

/// A calendar date.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CivilDate {
    year: u16,
    month: u8,
    day: u8,
}

impl CivilDate {
    /// Parses `YYYY-MM-DD`; `None` for another shape or a day the month lacks.
    pub fn parse(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        if bytes.len() != 10 || bytes.get(4) != Some(&b'-') || bytes.get(7) != Some(&b'-') {
            return None;
        }
        let number = |range: std::ops::Range<usize>| -> Option<u16> {
            let part = text.get(range)?;
            if !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            part.parse().ok()
        };
        let year = number(0..4)?;
        let month = u8::try_from(number(5..7)?).ok()?;
        let day = u8::try_from(number(8..10)?).ok()?;
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let days = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => return None,
        };
        (1..=days)
            .contains(&day)
            .then_some(Self { year, month, day })
    }

    /// The year.
    pub const fn year(self) -> u16 {
        self.year
    }

    /// The month, 1..=12.
    pub const fn month(self) -> u8 {
        self.month
    }

    /// The day of the month, from 1.
    pub const fn day(self) -> u8 {
        self.day
    }
}

impl std::fmt::Display for CivilDate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{:04}-{:02}-{:02}",
            self.year, self.month, self.day
        )
    }
}

/// A catalogue model's prices per token, and per request.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ModelPricingView {
    /// Per prompt token.
    pub prompt: PriceView,
    /// Per completion token.
    pub completion: PriceView,
    /// Per cached prompt token read.
    pub cache_read: Option<PriceView>,
    /// Per cached prompt token written.
    pub cache_write: Option<PriceView>,
    /// Per internal reasoning token.
    pub reasoning: Option<PriceView>,
    /// Per request.
    pub request: Option<PriceView>,
}

/// Reasoning support of a catalogue model.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ReasoningSupportView {
    /// Whether reasoning cannot be turned off.
    pub mandatory: ReasoningRequirement,
    /// Supported efforts.
    pub efforts: Vec<ReasoningLevel>,
    /// Whether a token budget is accepted.
    pub budget: ReasoningBudgetSupport,
}

/// One catalogue model.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelView {
    /// Routable model id.
    pub id: String,
    /// Display name; may be empty.
    pub name: String,
    /// Context window in tokens.
    pub context_length: Option<u32>,
    /// Largest completion of the top provider.
    pub max_completion_tokens: Option<u32>,
    /// Prices.
    pub pricing: ModelPricingView,
    /// Supported request parameters.
    pub params: Vec<ModelParam>,
    /// Reasoning support; `None` if not described.
    pub reasoning: Option<ReasoningSupportView>,
    /// Input modalities.
    pub input: Vec<Modality>,
    /// When the model is retired.
    pub expires_on: Option<CivilDate>,
}

impl ModelView {
    /// Whether the model lists `param` as supported.
    pub fn supports(&self, param: ModelParam) -> bool {
        self.params.contains(&param)
    }

    /// The listed context window, for a profile that uses this model.
    pub fn context_window(&self) -> Option<ContextWindow> {
        self.context_length.map(|tokens| ContextWindow {
            tokens,
            source: WindowSource::Catalogue,
        })
    }
}

/// One page of catalogue models in upstream order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelPageView {
    /// The models.
    pub models: Vec<ModelView>,
    /// Continuation; `None` on the last page.
    pub next: Option<PageCursor>,
    /// Matching models over all pages.
    pub total: u32,
    /// Catalogue snapshot generation the page was cut from.
    pub generation: u64,
    /// When the snapshot was fetched.
    pub fetched_at: Timestamp,
    /// Whether the last refresh failed and the snapshot is older.
    pub freshness: CatalogFreshness,
    /// [`PageReset::Reset`] when `after` named an older snapshot and paging
    /// restarted at the first model: drop earlier pages.
    pub reset: PageReset,
}

/// One model id reported by a saved OpenAI-compatible profile.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalModelView {
    /// Endpoint model id.
    pub id: String,
    /// Context window in tokens, when known.
    pub context_window_tokens: Option<u32>,
}

impl LocalModelView {
    /// The reported context window, for a profile that uses this model.
    pub fn context_window(&self) -> Option<ContextWindow> {
        self.context_window_tokens.map(|tokens| ContextWindow {
            tokens,
            source: WindowSource::Server,
        })
    }
}

/// Result of listing models through one saved profile.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalModelsView {
    /// Profile that the master checked.
    pub profile_id: id_base::ProfileId,
    /// Saved profile revision whose endpoint supplied this result.
    pub profile_revision: u32,
    /// Model id configured on the profile.
    pub configured_model: String,
    /// Whether a list was returned or why it was unavailable.
    pub status: LocalModelListStatus,
    /// Models returned only for [`LocalModelListStatus::Listed`].
    pub models: Vec<LocalModelView>,
}

/// Default editable base URL for a local inference server.
pub const NINFER_LOCAL_BASE_URL: &str = "http://127.0.0.1:30000/v1";

/// Result of probing an unsaved local endpoint.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProbedLocalModelsView {
    /// Whether a list was returned or why it was unavailable.
    pub status: LocalModelListStatus,
    /// Models returned only for [`LocalModelListStatus::Listed`].
    pub models: Vec<LocalModelView>,
}
