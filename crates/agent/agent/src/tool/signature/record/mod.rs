//! Declared types: scalars, and lists of scalars or flat records.
use crate::prelude::*;

use super::{FieldDecl, MAX_FIELD_NAME_BYTES, MAX_SIGNATURE_FIELDS, repeats};

/// The type of one declared field.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FieldType {
    /// A flag.
    Bool,
    /// An integer.
    Int,
    /// Text.
    Text,
    /// A list; always present, and empty when there is nothing.
    List(ItemType),
}

/// The type of a list's items.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ItemType {
    /// An integer.
    Int,
    /// Text.
    Text,
    /// A flat record.
    Record(RecordDecl),
}

/// A named record whose fields are scalars.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordDecl {
    name: String,
    fields: Vec<FieldDecl>,
}

impl RecordDecl {
    /// Validates a record. Tools that share a record declare it alike.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] for an empty or long name, and for no fields,
    /// more than [`MAX_SIGNATURE_FIELDS`], a repeated name or a list among them. No side effects.
    pub fn try_new(name: impl Into<String>, fields: Vec<FieldDecl>) -> Result<Self, Error> {
        let name = name.into();
        let nested = fields
            .iter()
            .any(|field| matches!(field.ty(), FieldType::List(_)));
        if !crate::text::is_label(&name, MAX_FIELD_NAME_BYTES)
            || fields.is_empty()
            || fields.len() > MAX_SIGNATURE_FIELDS
            || repeats(&fields)
            || nested
        {
            return Err(agent_err!(InvalidRequest, "record declaration is invalid"));
        }
        Ok(Self { name, fields })
    }

    /// Returns the record name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the fields, in the order records hold them.
    pub fn fields(&self) -> &[FieldDecl] {
        &self.fields
    }

    /// Whether `records` has these fields and fitting values in every row.
    fn fits(&self, records: &Records) -> bool {
        records
            .names()
            .iter()
            .eq(self.fields.iter().map(|field| &field.name))
            && records.rows().iter().all(|row| {
                let mut cells = self.fields.iter().zip(row);
                cells.all(|(field, value)| field.fits(Some(value)))
            })
    }
}

impl ItemType {
    /// Whether every item of `value` has this type.
    pub(super) fn fits(&self, value: &FieldValue) -> bool {
        match (self, value) {
            (Self::Record(record), FieldValue::Records(records)) => record.fits(records),
            (Self::Int, FieldValue::List(items)) => {
                items.iter().all(|item| matches!(item, FieldValue::Int(_)))
            }
            (Self::Text, FieldValue::List(items)) => {
                items.iter().all(|item| matches!(item, FieldValue::Text(_)))
            }
            _ => false,
        }
    }
}
