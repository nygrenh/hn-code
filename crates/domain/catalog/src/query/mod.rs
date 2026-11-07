//! Read-side paging and filters.
use crate::prelude::*;

text_newtype!(
    /// A raw title search query (S3-3 §2.3).
    TitleSearchQuery,
    "title_query",
    1,
    256
);

/// Whether archived entities are part of a read.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ArchivedFilter {
    /// Only entities that are not archived.
    Exclude,
    /// Archived entities too.
    Include,
}

/// A bounded page size, so that no port read is unbounded by accident.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PageLimit(u16);

/// One page of a keyset-paged read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Page<T, C> {
    /// The rows of this page.
    pub items: Vec<T>,
    /// The position to continue from; `None` on the last page.
    pub next: Option<C>,
}

/// Which sessions a list, search or feed view shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionFilter {
    /// Restricts the view to one project.
    pub project: Option<ProjectId>,
    /// Whether archived sessions are shown.
    pub archived: ArchivedFilter,
}

/// Keyset position in the `(last_activity_at DESC, session_id)` session order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionPageCursor {
    /// `last_activity_at` of the last row returned.
    pub last_activity_at: Timestamp,
    /// `session_id` of the last row returned.
    pub session_id: SessionId,
}

impl PageLimit {
    /// The largest page any catalog read returns.
    pub const MAX: u16 = 1024;

    /// Returns the size.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

impl TryFrom<u16> for PageLimit {
    type Error = Error;

    fn try_from(value: u16) -> Result<Self, Error> {
        if (1..=Self::MAX).contains(&value) {
            Ok(Self(value))
        } else {
            Err(catalog_err!(
                Invalid { field: "limit" },
                "page limit is out of range"
            ))
        }
    }
}

impl TitleSearchQuery {
    /// Returns the `LIKE ... ESCAPE '\'` pattern over `title_fold`.
    #[must_use]
    pub fn like_pattern(&self) -> String {
        let folded = self.as_str().to_lowercase();
        let mut pattern = String::with_capacity(folded.len() + 2);
        pattern.push('%');
        for character in folded.chars() {
            if matches!(character, '%' | '_' | '\\') {
                pattern.push('\\');
            }
            pattern.push(character);
        }
        pattern.push('%');
        pattern
    }
}
