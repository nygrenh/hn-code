//! Keyset page assembly.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use catalog::{Page, PageLimit};

/// Rows to fetch: one more than the page, to learn whether another page follows.
pub(crate) fn fetch_count(limit: PageLimit) -> i64 {
    i64::from(limit.get()) + 1
}

/// Cuts rows fetched with [`fetch_count`] into a page.
pub(crate) fn into_page<T, C>(
    mut rows: Vec<T>,
    limit: PageLimit,
    cursor: impl Fn(&T) -> C,
) -> Page<T, C> {
    let more = rows.len() > usize::from(limit.get());
    rows.truncate(usize::from(limit.get()));
    let next = if more { rows.last().map(cursor) } else { None };
    Page { items: rows, next }
}

/// The row count of a plain bounded list.
pub(crate) fn list_count(limit: PageLimit) -> i64 {
    i64::from(limit.get())
}
