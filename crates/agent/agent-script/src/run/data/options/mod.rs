//! The keywords of the data functions.
use crate::prelude::*;

use frame_protocol::{RaisedKind, SafeError};

use super::raise;

/// Keywords a script passed to one function, taken one by one.
pub(super) struct Options {
    function: &'static str,
    fields: Vec<(String, Value)>,
}

impl Options {
    pub(super) fn new(function: &'static str, options: Option<Value>) -> Result<Self, SafeError> {
        let fields = match options {
            None | Some(Value::None) => Vec::new(),
            Some(Value::Map(fields)) => fields,
            Some(_) => {
                return Err(raise(
                    RaisedKind::Type,
                    format!("{function} takes its options as keywords"),
                ));
            }
        };
        Ok(Self { function, fields })
    }

    fn take(&mut self, name: &str) -> Option<Value> {
        let index = self.fields.iter().position(|(given, _)| given == name)?;
        Some(self.fields.swap_remove(index).1)
    }

    /// Takes an integer from `least` to `most`.
    pub(super) fn number(
        &mut self,
        name: &str,
        least: u64,
        most: u64,
    ) -> Result<Option<u64>, SafeError> {
        let Some(value) = self.take(name) else {
            return Ok(None);
        };
        let number = match value {
            Value::Integer(number) => u64::try_from(number).ok(),
            _ => None,
        };
        number
            .filter(|number| (least..=most).contains(number))
            .map(Some)
            .ok_or_else(|| {
                let bound = if most == u64::MAX {
                    format!("{name} must be an integer of at least {least}")
                } else {
                    format!("{name} must be an integer from {least} to {most}")
                };
                raise(RaisedKind::Value, bound)
            })
    }

    /// Takes a text that is not empty.
    pub(super) fn text(&mut self, name: &str) -> Result<Option<String>, SafeError> {
        match self.take(name) {
            None => Ok(None),
            Some(Value::String(text)) if !text.is_empty() => Ok(Some(text)),
            Some(_) => Err(raise(
                RaisedKind::Value,
                format!("{name} must be a string that is not empty"),
            )),
        }
    }

    /// Refuses a keyword nothing took.
    pub(super) fn finish(self) -> Result<(), SafeError> {
        match self.fields.first() {
            None => Ok(()),
            Some((name, _)) => Err(raise(
                RaisedKind::Type,
                format!("{} has no option `{name}`", self.function),
            )),
        }
    }
}
