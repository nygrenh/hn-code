//! Catalogue reads: the filter, the page cursor and the page cut from a snapshot.
use crate::prelude::*;

use agent::{ModelDescriptor, SupportedParams};
use catalog::PageLimit;
use time_base::Timestamp;

use super::cache::CatalogSnapshot;

/// Longest [`ModelSearch`], in bytes.
pub const MAX_MODEL_SEARCH_BYTES: usize = 64;

/// A case-insensitive substring of a model's id or name: 1 to
/// [`MAX_MODEL_SEARCH_BYTES`] bytes without control characters.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ModelSearch(String);

impl ModelSearch {
    /// The lowercased search text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn matches(&self, model: &ModelDescriptor) -> bool {
        model.id.as_str().to_lowercase().contains(&self.0)
            || model.name.as_str().to_lowercase().contains(&self.0)
    }
}

impl TryFrom<&str> for ModelSearch {
    type Error = Error;

    fn try_from(value: &str) -> Result<Self, Error> {
        if value.is_empty()
            || value.len() > MAX_MODEL_SEARCH_BYTES
            || value.chars().any(char::is_control)
        {
            return Err(master_runtime_err!(
                Invalid { field: "query" },
                "model search is empty, too long or has a control character"
            ));
        }
        Ok(Self(value.to_lowercase()))
    }
}

/// Whether a read may use the cached catalogue.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum RefreshPolicy {
    /// Use the cache; fetch only when it is empty or expired.
    #[default]
    Cached,
    /// Fetch first unless a fetch started within `catalog_min_refresh`.
    Refresh,
}

/// Which catalogue models a read lists.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ModelQuery {
    /// Keeps models whose id or name contains this text.
    pub search: Option<ModelSearch>,
    /// Keeps models supporting every one of these parameters.
    pub require: SupportedParams,
    /// Cache policy.
    pub refresh: RefreshPolicy,
}

/// A catalogue snapshot's generation; it grows with every successful fetch.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CatalogGeneration(u64);

impl CatalogGeneration {
    /// The generation number.
    pub const fn get(self) -> u64 {
        self.0
    }

    /// The generation after `previous` for a snapshot fetched at `fetched_at`; seeding
    /// it from the clock keeps cursors of an earlier process from matching.
    pub(crate) fn next(previous: Option<Self>, fetched_at: Timestamp) -> Self {
        let clock = u64::try_from(fetched_at.unix_millis()).unwrap_or(0);
        let after = previous.map_or(1, |previous| previous.0.saturating_add(1));
        Self(after.max(clock))
    }
}

impl From<u64> for CatalogGeneration {
    fn from(value: u64) -> Self {
        Self(value)
    }
}

/// Where the next page starts: an offset into the filtered models of one generation.
///
/// Cursors come back from clients, so any value is accepted: a cursor of another
/// generation restarts at the first page, one past the end yields an empty page.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ModelPageCursor {
    generation: CatalogGeneration,
    offset: u32,
}

impl ModelPageCursor {
    /// A cursor at `offset` of `generation`.
    pub const fn new(generation: CatalogGeneration, offset: u32) -> Self {
        Self { generation, offset }
    }

    /// The generation it was cut from.
    pub const fn generation(self) -> CatalogGeneration {
        self.generation
    }

    /// The offset of the next model.
    pub const fn offset(self) -> u32 {
        self.offset
    }
}

/// Whether the snapshot is current.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CatalogFreshness {
    /// Fetched within `catalog_ttl` and the last fetch succeeded.
    Fresh,
    /// Expired, or the last fetch failed; this is the newest snapshot held.
    Stale,
}

/// How the cursor was applied.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PageContinuation {
    /// The page follows the cursor, or is the first page.
    Continued,
    /// The cursor named an older generation; the page is the first one.
    Restarted,
}

/// One page of catalogue models in the provider's order. A passive record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelPage {
    /// The models of this page.
    pub models: Vec<ModelDescriptor>,
    /// Where the next page starts; `None` on the last page.
    pub next: Option<ModelPageCursor>,
    /// Matching models over all pages.
    pub total: u32,
    /// The snapshot generation.
    pub generation: CatalogGeneration,
    /// When the snapshot was fetched.
    pub fetched_at: Timestamp,
    /// Whether the snapshot is current.
    pub freshness: CatalogFreshness,
    /// How the cursor was applied.
    pub continuation: PageContinuation,
}

/// Cuts one page of `snapshot`'s models matching `query`.
pub(crate) fn cut(
    snapshot: &CatalogSnapshot,
    freshness: CatalogFreshness,
    query: &ModelQuery,
    after: Option<ModelPageCursor>,
    limit: PageLimit,
) -> ModelPage {
    let generation = snapshot.generation();
    let (offset, continuation) = match after {
        None => (0, PageContinuation::Continued),
        Some(cursor) if cursor.generation == generation => {
            (cursor.offset, PageContinuation::Continued)
        }
        Some(_) => (0, PageContinuation::Restarted),
    };
    let matching: Vec<&ModelDescriptor> = snapshot
        .models()
        .iter()
        .filter(|model| query.require.is_subset(model.supported))
        .filter(|model| {
            query
                .search
                .as_ref()
                .is_none_or(|search| search.matches(model))
        })
        .collect();
    // A catalogue holds at most `MAX_CATALOG_MODELS`, so the count fits.
    let total = u32::try_from(matching.len()).unwrap_or(u32::MAX);
    let start = usize::try_from(offset).unwrap_or(usize::MAX);
    let models: Vec<ModelDescriptor> = matching
        .into_iter()
        .skip(start)
        .take(usize::from(limit.get()))
        .cloned()
        .collect();
    let end = offset.saturating_add(u32::try_from(models.len()).unwrap_or(u32::MAX));
    let next = (end < total && !models.is_empty()).then_some(ModelPageCursor::new(generation, end));
    ModelPage {
        models,
        next,
        total,
        generation,
        fetched_at: snapshot.fetched_at(),
        freshness,
        continuation,
    }
}
