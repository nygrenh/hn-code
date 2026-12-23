//! The typed result of a tool call, as a script received it.
use crate::prelude::*;

use serde::{Deserialize, Serialize};

use crate::{
    BlobRef, BoundedText, BoundedVec,
    check::{Check, CheckMode},
};

/// Media type of a blob that holds encoded [`ResultFields`].
pub const RESULT_MEDIA_TYPE: &str = "application/vnd.hn-code.result+postcard";

/// Largest encoded [`ResultFields`] an event holds itself.
pub const MAX_INLINE_RESULT_BYTES: usize = 4096;

/// Largest encoded [`ResultFields`] at all.
pub const MAX_RESULT_BYTES: usize = 2 * 1024 * 1024;

/// What a tool returned to its script, apart from its text.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ToolResult {
    /// Whether data the script asked for is missing.
    pub truncated: bool,
    /// The limit that cut it, or what else is wrong with it.
    pub reason: Option<BoundedText<40>>,
    pub fields: ResultContent,
}

/// The fields, in the event or in a blob of [`RESULT_MEDIA_TYPE`]. Closed (E7).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ResultContent {
    /// At most [`MAX_INLINE_RESULT_BYTES`] encoded.
    Inline(ResultFields),
    Blob(BlobRef),
}

/// The named fields, sorted by name.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResultFields(BoundedVec<ResultField, 32>);

/// One named field.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResultField {
    pub name: BoundedText<64>,
    pub value: ResultValue,
}

/// The value of a field. Closed (E7).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ResultValue {
    Scalar(ResultScalar),
    List(BoundedVec<ResultScalar, 5000>),
    Records(ResultRecords),
}

/// A value that holds no other. Closed (E7).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ResultScalar {
    Null,
    Bool(bool),
    Int(i64),
    Text(BoundedText<16_384>),
}

/// A list of records with the same fields, named once.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResultRecords {
    pub names: BoundedVec<BoundedText<64>, 32>,
    /// One value per name in every row.
    pub rows: BoundedVec<BoundedVec<ResultScalar, 32>, 5000>,
}

impl ToolResult {
    /// Checks a result that was read from outside an event.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidField`] for an empty reason, malformed fields, fields too large
    /// for an event, or a blob of another type or size.
    pub fn validate(&self) -> Result<(), Error> {
        self.check(CheckMode::Read)
    }
}

impl ResultFields {
    /// Wraps `fields`, sorted by name.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::TooLong`] for too many fields, and [`ErrorKind::InvalidField`] for an
    /// empty or repeated name or a record row of the wrong length.
    pub fn new(mut fields: Vec<ResultField>) -> Result<Self, Error> {
        fields.sort_by(|left, right| left.name.cmp(&right.name));
        let fields = Self(BoundedVec::new(fields)?);
        fields.check(CheckMode::Write)?;
        Ok(fields)
    }

    /// Returns the fields, sorted by name.
    pub fn as_slice(&self) -> &[ResultField] {
        self.0.as_slice()
    }

    /// Encodes the fields as an event or a blob holds them.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::TooLong`] above [`MAX_RESULT_BYTES`], and [`ErrorKind::Encode`].
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        let bytes = serde_base::encode(self)
            .map_err(|error| records_err!(Encode, "tool result cannot be encoded", error))?;
        crate::text::check_len(bytes.len(), MAX_RESULT_BYTES)?;
        Ok(bytes)
    }

    /// Decodes the content of a result blob.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::encode`] and [`Self::new`], and those of a strict decode.
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        crate::text::check_len(bytes.len(), MAX_RESULT_BYTES)?;
        let fields: Self =
            serde_base::decode_strict(bytes).map_err(crate::encoded::map_decode_error)?;
        fields.check(CheckMode::Read)?;
        Ok(fields)
    }
}

fn invalid(message: &'static str) -> Error {
    records_err!(InvalidField { field: "result" }, message)
}

impl Check for ResultFields {
    fn check(&self, _: CheckMode) -> Result<(), Error> {
        let fields = self.0.as_slice();
        let sorted = fields
            .iter()
            .zip(fields.iter().skip(1))
            .all(|(left, right)| left.name < right.name);
        if !sorted || fields.iter().any(|field| field.name.is_empty()) {
            return Err(invalid("result fields must have sorted, unique names"));
        }
        let whole = fields.iter().all(|field| match &field.value {
            ResultValue::Records(records) => records
                .rows
                .iter()
                .all(|row| row.len() == records.names.len()),
            ResultValue::Scalar(_) | ResultValue::List(_) => true,
        });
        if !whole {
            return Err(invalid("a result record misses a value"));
        }
        Ok(())
    }
}

impl Check for ToolResult {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        if self.reason.as_ref().is_some_and(BoundedText::is_empty) {
            return Err(invalid("a result reason is empty"));
        }
        match &self.fields {
            ResultContent::Inline(fields) => {
                fields.check(mode)?;
                if fields.encode()?.len() > MAX_INLINE_RESULT_BYTES {
                    return Err(invalid("result fields are too large for an event"));
                }
            }
            ResultContent::Blob(blob) => {
                blob.check(mode)?;
                if blob.media_type.as_str() != RESULT_MEDIA_TYPE
                    || blob.size > MAX_RESULT_BYTES as u64
                {
                    return Err(invalid("result blob has the wrong type or size"));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
