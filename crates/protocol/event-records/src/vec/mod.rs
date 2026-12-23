//! Count-bounded lists (rule E6); order is semantic and kept.
use crate::prelude::*;

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::check::{Check, CheckMode};

/// A list of at most `MAX` items, checked on construction and decode.
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct BoundedVec<T, const MAX: usize>(Vec<T>);

impl<T, const MAX: usize> BoundedVec<T, MAX> {
    /// The count bound.
    pub const MAX_LEN: usize = MAX;

    /// Returns an empty list.
    pub const fn empty() -> Self {
        Self(Vec::new())
    }

    /// Wraps `items` if they fit the bound.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::TooLong`] when there are more than `MAX` items.
    pub fn new(items: Vec<T>) -> Result<Self, Error> {
        crate::text::check_len(items.len(), MAX)?;
        Ok(Self(items))
    }

    /// Appends a value if there is room, returning whether it was retained.
    pub fn push_if_room(&mut self, item: T) -> bool {
        if self.0.len() == MAX {
            return false;
        }
        self.0.push(item);
        true
    }

    /// Borrows the items in order.
    pub fn as_slice(&self) -> &[T] {
        &self.0
    }

    /// Iterates the items in order.
    pub fn iter(&self) -> std::slice::Iter<'_, T> {
        self.0.iter()
    }

    /// Returns the items.
    pub fn into_vec(self) -> Vec<T> {
        self.0
    }

    /// Returns `true` when there are no items.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns the item count.
    pub fn len(&self) -> usize {
        self.0.len()
    }
}

impl<T, const MAX: usize> AsRef<[T]> for BoundedVec<T, MAX> {
    fn as_ref(&self) -> &[T] {
        &self.0
    }
}

impl<T, const MAX: usize> Default for BoundedVec<T, MAX> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<T, const MAX: usize> TryFrom<Vec<T>> for BoundedVec<T, MAX> {
    type Error = Error;

    fn try_from(items: Vec<T>) -> Result<Self, Error> {
        Self::new(items)
    }
}

impl<T, const MAX: usize> From<BoundedVec<T, MAX>> for Vec<T> {
    fn from(items: BoundedVec<T, MAX>) -> Self {
        items.0
    }
}

impl<'a, T, const MAX: usize> IntoIterator for &'a BoundedVec<T, MAX> {
    type IntoIter = std::slice::Iter<'a, T>;
    type Item = &'a T;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<T, const MAX: usize> fmt::Debug for BoundedVec<T, MAX>
where
    T: fmt::Debug,
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_list().entries(&self.0).finish()
    }
}

impl<T, const MAX: usize> Serialize for BoundedVec<T, MAX>
where
    T: Serialize,
{
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.0.serialize(serializer)
    }
}

impl<'de, T, const MAX: usize> Deserialize<'de> for BoundedVec<T, MAX>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let items = Vec::<T>::deserialize(deserializer)?;
        if items.len() > MAX {
            return Err(de::Error::invalid_length(
                items.len(),
                &"a list within its bound",
            ));
        }
        Ok(Self(items))
    }
}

impl<T, const MAX: usize> Check for BoundedVec<T, MAX>
where
    T: Check,
{
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        self.0.iter().try_for_each(|item| item.check(mode))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_vec_supports_borrowed_and_owned_iteration() {
        let items = BoundedVec::<_, 3>::try_from(vec![1, 2]).expect("bounded list");
        assert_eq!(items.as_ref(), [1, 2]);
        assert_eq!((&items).into_iter().copied().collect::<Vec<_>>(), [1, 2]);
        let owned: Vec<_> = items.into();
        assert_eq!(owned, [1, 2]);
    }
}
