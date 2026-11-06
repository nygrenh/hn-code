//! Helpers for values carried as a canonical string in human-readable formats.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{fmt, str::FromStr};

use serde::{Deserializer, de::Visitor};

/// Deserializes a string (borrowed or owned) and converts it with `parse`.
///
/// # Errors
///
/// Returns a deserializer error when the value is not a string or `parse`
/// fails; the parse error's `Display` text becomes the message.
pub fn deserialize_with<'de, D, T, E, F>(
    deserializer: D,
    expecting: &'static str,
    parse: F,
) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    E: fmt::Display,
    F: FnOnce(&str) -> Result<T, E>,
{
    deserializer.deserialize_str(TextVisitor { expecting, parse })
}

/// Deserializes a string with `T::from_str`.
///
/// # Errors
///
/// Returns a deserializer error when the value is not a string or does not parse.
pub fn deserialize_from_str<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: FromStr,
    T::Err: fmt::Display,
{
    deserialize_with(deserializer, "a canonical text value", T::from_str)
}

struct TextVisitor<F> {
    expecting: &'static str,
    parse: F,
}

impl<T, E, F> Visitor<'_> for TextVisitor<F>
where
    E: fmt::Display,
    F: FnOnce(&str) -> Result<T, E>,
{
    type Value = T;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.expecting)
    }

    fn visit_str<DeError>(self, value: &str) -> Result<Self::Value, DeError>
    where
        DeError: serde::de::Error,
    {
        (self.parse)(value).map_err(DeError::custom)
    }
}
