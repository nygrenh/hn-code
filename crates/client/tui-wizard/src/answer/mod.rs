//! Values a wizard collects.
use crate::prelude::*;

use std::collections::BTreeMap;
use zeroize::Zeroize;

/// A secret string that is wiped on drop and never printed by `Debug`.
///
/// Growing the buffer while typing can leave earlier copies in freed memory;
/// the final value is wiped.
#[derive(Clone, Eq, PartialEq)]
pub struct Secret(String);

impl Secret {
    /// Wraps `value`.
    pub const fn new(value: String) -> Self {
        Self(value)
    }

    /// The secret text; handle with care.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Number of characters.
    pub fn chars(&self) -> usize {
        self.0.chars().count()
    }

    /// True when empty.
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Secret({} chars)", self.chars())
    }
}

/// What one step produced.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Answer {
    /// The key of the chosen list item.
    Choice(String),
    /// Free text.
    Text(String),
    /// Secret text.
    Secret(Secret),
    /// Yes or no.
    Bool(bool),
}

/// The answers collected so far, by step id.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Answers(BTreeMap<String, Answer>);

impl Answers {
    pub(crate) fn insert(&mut self, id: &StepId, answer: Answer) {
        self.0.insert(id.as_str().to_owned(), answer);
    }

    /// The answer of step `id`, if it has one.
    pub fn get(&self, id: &str) -> Option<&Answer> {
        self.0.get(id)
    }

    /// The text answer of `id`.
    pub fn text(&self, id: &str) -> Option<&str> {
        match self.get(id) {
            Some(Answer::Text(text)) => Some(text),
            _ => None,
        }
    }

    /// The chosen item key of `id`.
    pub fn choice(&self, id: &str) -> Option<&str> {
        match self.get(id) {
            Some(Answer::Choice(key)) => Some(key),
            _ => None,
        }
    }

    /// The yes/no answer of `id`.
    pub fn flag(&self, id: &str) -> Option<bool> {
        match self.get(id) {
            Some(Answer::Bool(value)) => Some(*value),
            _ => None,
        }
    }

    /// The secret answer of `id`.
    pub fn secret(&self, id: &str) -> Option<&Secret> {
        match self.get(id) {
            Some(Answer::Secret(secret)) => Some(secret),
            _ => None,
        }
    }
}
