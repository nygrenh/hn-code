//! Byte-bounded text and byte strings (rules E4, E5).
use crate::prelude::*;

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::check::{Check, CheckMode};

/// UTF-8 text of at most `MAX` bytes, checked on construction and decode.
#[derive(Clone, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct BoundedText<const MAX: usize>(String);

impl<const MAX: usize> BoundedText<MAX> {
    /// The byte bound.
    pub const MAX_BYTES: usize = MAX;

    /// Wraps `text` if it fits the bound.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::TooLong`] when `text` is longer than `MAX` bytes.
    pub fn new(text: impl Into<String>) -> Result<Self, Error> {
        let text = text.into();
        check_len(text.len(), MAX)?;
        Ok(Self(text))
    }

    /// Keeps the longest prefix of `text` that fits and ends on a char boundary.
    pub fn truncated(text: &str) -> Self {
        let end = (0..=text.len().min(MAX))
            .rev()
            .find(|index| text.is_char_boundary(*index))
            .unwrap_or_default();
        Self(text.get(..end).unwrap_or_default().to_owned())
    }

    /// Borrows the text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns the text.
    pub fn into_string(self) -> String {
        self.0
    }

    /// Returns `true` for the empty string.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns the byte length.
    pub fn len(&self) -> usize {
        self.0.len()
    }
}

impl<const MAX: usize> AsRef<str> for BoundedText<MAX> {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl<const MAX: usize> TryFrom<String> for BoundedText<MAX> {
    type Error = Error;

    fn try_from(text: String) -> Result<Self, Error> {
        Self::new(text)
    }
}

impl<const MAX: usize> TryFrom<&str> for BoundedText<MAX> {
    type Error = Error;

    fn try_from(text: &str) -> Result<Self, Error> {
        Self::new(text)
    }
}

impl<const MAX: usize> From<BoundedText<MAX>> for String {
    fn from(text: BoundedText<MAX>) -> Self {
        text.0
    }
}

impl<const MAX: usize> fmt::Debug for BoundedText<MAX> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, formatter)
    }
}

impl<const MAX: usize> fmt::Display for BoundedText<MAX> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl<const MAX: usize> Serialize for BoundedText<MAX> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.0)
    }
}

impl<'de, const MAX: usize> Deserialize<'de> for BoundedText<MAX> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let text = String::deserialize(deserializer)?;
        if text.len() > MAX {
            return Err(de::Error::invalid_length(
                text.len(),
                &"text within its byte bound",
            ));
        }
        Ok(Self(text))
    }
}

impl<const MAX: usize> Check for BoundedText<MAX> {
    fn check(&self, _mode: CheckMode) -> Result<(), Error> {
        Ok(())
    }
}

/// A byte string of at most `MAX` bytes, checked on construction and decode.
#[derive(Clone, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct BoundedBytes<const MAX: usize>(Vec<u8>);

impl<const MAX: usize> BoundedBytes<MAX> {
    /// Wraps `bytes` if they fit the bound.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::TooLong`] when `bytes` is longer than `MAX`.
    pub fn new(bytes: Vec<u8>) -> Result<Self, Error> {
        check_len(bytes.len(), MAX)?;
        Ok(Self(bytes))
    }

    /// Borrows the bytes.
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    /// Returns the bytes.
    pub fn into_vec(self) -> Vec<u8> {
        self.0
    }
}

impl<const MAX: usize> AsRef<[u8]> for BoundedBytes<MAX> {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl<const MAX: usize> TryFrom<Vec<u8>> for BoundedBytes<MAX> {
    type Error = Error;

    fn try_from(bytes: Vec<u8>) -> Result<Self, Error> {
        Self::new(bytes)
    }
}

impl<const MAX: usize> From<BoundedBytes<MAX>> for Vec<u8> {
    fn from(bytes: BoundedBytes<MAX>) -> Self {
        bytes.0
    }
}

impl<const MAX: usize> fmt::Debug for BoundedBytes<MAX> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "BoundedBytes({} bytes)", self.0.len())
    }
}

impl<const MAX: usize> Serialize for BoundedBytes<MAX> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serde_base::byte_buf::serialize(&self.0, serializer)
    }
}

impl<'de, const MAX: usize> Deserialize<'de> for BoundedBytes<MAX> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let bytes = serde_base::byte_buf::deserialize(deserializer)?;
        if bytes.len() > MAX {
            return Err(de::Error::invalid_length(
                bytes.len(),
                &"bytes within their bound",
            ));
        }
        Ok(Self(bytes))
    }
}

pub(crate) fn check_len(actual: usize, max: usize) -> Result<(), Error> {
    if actual > max {
        return Err(records_err!(
            TooLong { max, actual },
            format!("value is {actual} long, the bound is {max}")
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_bytes_converts_back_to_vec() {
        let bytes = BoundedBytes::<4>::try_from(vec![1, 2]).expect("bounded bytes");
        assert_eq!(bytes.as_ref(), [1, 2]);
        let owned: Vec<u8> = bytes.into();
        assert_eq!(owned, [1, 2]);
    }
}
