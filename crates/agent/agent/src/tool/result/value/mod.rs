//! The values a typed result is made of.
use crate::prelude::*;

use std::fmt;

/// Largest text value, in bytes; any workspace path fits.
pub const MAX_RESULT_FIELD_TEXT_BYTES: usize = 16 * 1024;

/// Most items of one list.
pub const MAX_RESULT_LIST_ITEMS: usize = 5000;

/// What a value without text counts against the structure bound.
const SCALAR_BYTES: usize = 8;

/// A bounded value.
#[derive(Clone, Eq, PartialEq)]
pub enum FieldValue {
    /// No value.
    Null,
    /// A flag.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// Text, at most [`MAX_RESULT_FIELD_TEXT_BYTES`].
    Text(String),
    /// At most [`MAX_RESULT_LIST_ITEMS`] values that are not lists.
    List(Vec<FieldValue>),
    /// A list of flat records.
    Records(Records),
}

impl FieldValue {
    /// Returns what the value counts against [`crate::MAX_RESULT_STRUCTURE_BYTES`].
    pub fn bytes(&self) -> usize {
        match self {
            Self::Null | Self::Bool(_) | Self::Int(_) => SCALAR_BYTES,
            Self::Text(text) => text.len(),
            Self::List(items) => items.iter().map(Self::bytes).sum(),
            Self::Records(records) => records.bytes,
        }
    }

    /// Checks the bounds of one value; `Records` checked its own when it was built.
    pub(super) fn validate(&self) -> Result<(), Error> {
        match self {
            Self::List(items) => {
                if items.len() > MAX_RESULT_LIST_ITEMS {
                    return Err(agent_err!(InvalidRequest, "result list is too long"));
                }
                items.iter().try_for_each(Self::validate_scalar)
            }
            Self::Records(_) => Ok(()),
            scalar => scalar.validate_scalar(),
        }
    }

    fn validate_scalar(&self) -> Result<(), Error> {
        match self {
            Self::List(_) | Self::Records(_) => {
                Err(agent_err!(InvalidRequest, "result lists cannot nest"))
            }
            Self::Text(text) if text.len() > MAX_RESULT_FIELD_TEXT_BYTES => {
                Err(agent_err!(InvalidRequest, "result field text is too large"))
            }
            _ => Ok(()),
        }
    }
}

impl fmt::Debug for FieldValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => formatter.write_str("Null"),
            Self::Bool(value) => formatter.debug_tuple("Bool").field(value).finish(),
            Self::Int(value) => formatter.debug_tuple("Int").field(value).finish(),
            Self::Text(text) => formatter
                .debug_struct("Text")
                .field("bytes", &text.len())
                .finish(),
            Self::List(items) => formatter
                .debug_struct("List")
                .field("items", &items.len())
                .finish(),
            Self::Records(records) => records.fmt(formatter),
        }
    }
}

/// A list of flat records that all have the same fields, which are named once.
#[derive(Clone, Eq, PartialEq)]
pub struct Records {
    names: Vec<String>,
    rows: Vec<Vec<FieldValue>>,
    bytes: usize,
}

impl Records {
    /// Creates an empty list whose records have the fields `names`, in this order.
    pub fn new<N: Into<String>>(names: impl IntoIterator<Item = N>) -> Self {
        Self {
            names: names.into_iter().map(Into::into).collect(),
            rows: Vec::new(),
            bytes: 0,
        }
    }

    /// Appends a record; `row` holds one value per field, in order.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `row` has another length, a list or a
    /// long text, or when the list is full. The list is unchanged then.
    pub fn push(&mut self, row: Vec<FieldValue>) -> Result<(), Error> {
        if row.len() != self.names.len() {
            return Err(agent_err!(InvalidRequest, "record has the wrong fields"));
        }
        if self.rows.len() >= MAX_RESULT_LIST_ITEMS {
            return Err(agent_err!(InvalidRequest, "result list is too long"));
        }
        row.iter().try_for_each(FieldValue::validate_scalar)?;
        self.bytes += row.iter().map(FieldValue::bytes).sum::<usize>();
        self.rows.push(row);
        Ok(())
    }

    /// Returns the field names, in order.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Returns the records; each has one value per name.
    pub fn rows(&self) -> &[Vec<FieldValue>] {
        &self.rows
    }

    /// Returns the number of records.
    pub const fn len(&self) -> usize {
        self.rows.len()
    }

    /// Returns whether there is no record.
    pub const fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

impl fmt::Debug for Records {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Records")
            .field("names", &self.names)
            .field("rows", &self.rows.len())
            .field("bytes", &self.bytes)
            .finish()
    }
}
