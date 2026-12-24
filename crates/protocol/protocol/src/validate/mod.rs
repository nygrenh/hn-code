//! Shared bounds checks run after decode and before encode in every codec.
use crate::prelude::*;

use crate::types::WireBytes;

/// Why a bounded field was rejected; maps to `invalid_request{field, reason}`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BoundReason {
    /// Shorter than its minimum (bytes or entries).
    TooShort,
    /// Longer than its byte cap.
    TooLong,
    /// More list entries than allowed.
    TooMany,
    /// A number outside its range.
    OutOfRange,
    /// A forbidden character or shape.
    Malformed,
}

/// Bounds check of one DTO (S3-2 §3.0).
///
/// Bounds are on decoded values; frame fit is checked separately on the
/// encoded frame (S4 R-14).
pub trait Validate {
    /// Checks every bounded field, recursively.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Bound`] naming the first offending field.
    fn validate(&self) -> Result<(), Error>;
}

impl<T: Validate> Validate for Option<T> {
    fn validate(&self) -> Result<(), Error> {
        self.as_ref().map_or(Ok(()), Validate::validate)
    }
}

pub(crate) fn bound(field: &'static str, reason: BoundReason) -> Error {
    protocol_err!(Bound { field, reason }, "field is out of bounds")
}

/// UTF-8 text with a byte length in `min..=max`.
pub(crate) fn text(field: &'static str, value: &str, min: usize, max: usize) -> Result<(), Error> {
    if value.len() < min {
        return Err(bound(field, BoundReason::TooShort));
    }
    if value.len() > max {
        return Err(bound(field, BoundReason::TooLong));
    }
    Ok(())
}

/// Optional text: `None` passes, `Some` is checked like [`text`].
pub(crate) fn opt_text(
    field: &'static str,
    value: Option<&str>,
    min: usize,
    max: usize,
) -> Result<(), Error> {
    value.map_or(Ok(()), |value| text(field, value, min, max))
}

/// A name: [`text`] plus no `/` and no NUL.
pub(crate) fn file_name(field: &'static str, value: &str, max: usize) -> Result<(), Error> {
    text(field, value, 1, max)?;
    if value.contains(['/', '\0']) {
        return Err(bound(field, BoundReason::Malformed));
    }
    Ok(())
}

/// A byte string of `min..=max` bytes.
pub(crate) fn bytes(
    field: &'static str,
    value: &WireBytes,
    min: usize,
    max: usize,
) -> Result<(), Error> {
    if value.len() < min {
        return Err(bound(field, BoundReason::TooShort));
    }
    if value.len() > max {
        return Err(bound(field, BoundReason::TooLong));
    }
    Ok(())
}

/// A list length in `min..=max`.
pub(crate) fn count(field: &'static str, len: usize, min: usize, max: usize) -> Result<(), Error> {
    if len < min {
        return Err(bound(field, BoundReason::TooShort));
    }
    if len > max {
        return Err(bound(field, BoundReason::TooMany));
    }
    Ok(())
}

/// A list length in `min..=max`, then every entry.
pub(crate) fn list<T: Validate>(
    field: &'static str,
    items: &[T],
    min: usize,
    max: usize,
) -> Result<(), Error> {
    count(field, items.len(), min, max)?;
    items.iter().try_for_each(Validate::validate)
}

/// A list of text entries, each with a byte cap.
pub(crate) fn text_list(
    field: &'static str,
    items: &[String],
    min: usize,
    max: usize,
    entry_max: usize,
) -> Result<(), Error> {
    count(field, items.len(), min, max)?;
    items
        .iter()
        .try_for_each(|item| text(field, item, 0, entry_max))
}

/// A number in `min..=max`.
pub(crate) fn range<T: PartialOrd>(
    field: &'static str,
    value: T,
    min: T,
    max: T,
) -> Result<(), Error> {
    if value < min || value > max {
        return Err(bound(field, BoundReason::OutOfRange));
    }
    Ok(())
}
