//! The `ext` tail every body ends with (rule E10).
use crate::prelude::*;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    BoundedBytes,
    check::{Check, CheckMode},
};

/// Maximum number of entries in an [`ExtList`].
pub const MAX_EXT_ENTRIES: usize = 8;

/// Maximum byte length of one [`Ext`] value.
pub const MAX_EXT_VALUE_BYTES: usize = 1024;

/// One extension entry: an append-only tag and its opaque value.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct Ext {
    /// Extension tag; no tag is registered in v10.
    pub tag: u16,
    /// Opaque value bytes.
    pub value: BoundedBytes<MAX_EXT_VALUE_BYTES>,
}

/// At most [`MAX_EXT_ENTRIES`] entries with strictly ascending tags.
///
/// Readers keep unknown tags; v10 writers write an empty list.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct ExtList(Vec<Ext>);

impl ExtList {
    /// The empty list every v10 writer uses.
    pub const fn empty() -> Self {
        Self(Vec::new())
    }

    /// Wraps `entries` if they fit the bound and their tags strictly ascend.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::TooLong`] for too many entries and
    /// [`ErrorKind::InvalidField`] for unsorted or duplicate tags.
    pub fn new(entries: Vec<Ext>) -> Result<Self, Error> {
        crate::text::check_len(entries.len(), MAX_EXT_ENTRIES)?;
        if !tags_ascend(&entries) {
            return Err(records_err!(
                InvalidField { field: "ext" },
                "ext tags must be strictly ascending"
            ));
        }
        Ok(Self(entries))
    }

    /// Borrows the entries in tag order.
    pub fn as_slice(&self) -> &[Ext] {
        &self.0
    }

    /// Finds the entry with `tag`.
    pub fn get(&self, tag: u16) -> Option<&Ext> {
        self.0.iter().find(|entry| entry.tag == tag)
    }

    /// Returns `true` when there are no entries.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl AsRef<[Ext]> for ExtList {
    fn as_ref(&self) -> &[Ext] {
        &self.0
    }
}

impl TryFrom<Vec<Ext>> for ExtList {
    type Error = Error;

    fn try_from(entries: Vec<Ext>) -> Result<Self, Self::Error> {
        Self::new(entries)
    }
}

impl From<ExtList> for Vec<Ext> {
    fn from(entries: ExtList) -> Self {
        entries.0
    }
}

impl<'a> IntoIterator for &'a ExtList {
    type Item = &'a Ext;
    type IntoIter = std::slice::Iter<'a, Ext>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl IntoIterator for ExtList {
    type Item = Ext;
    type IntoIter = std::vec::IntoIter<Ext>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl Serialize for ExtList {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ExtList {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let entries = Vec::<Ext>::deserialize(deserializer)?;
        if entries.len() > MAX_EXT_ENTRIES {
            return Err(de::Error::invalid_length(
                entries.len(),
                &"at most 8 ext entries",
            ));
        }
        if !tags_ascend(&entries) {
            return Err(de::Error::custom("ext tags must be strictly ascending"));
        }
        Ok(Self(entries))
    }
}

impl Check for ExtList {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        if mode == CheckMode::Write && !self.is_empty() {
            return Err(records_err!(
                UnregisteredExt,
                "no ext tag is registered, so writers must leave ext empty"
            ));
        }
        Ok(())
    }
}

fn tags_ascend(entries: &[Ext]) -> bool {
    entries.windows(2).all(|pair| match pair {
        [first, second] => first.tag < second.tag,
        _ => true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(tag: u16) -> Ext {
        Ext {
            tag,
            value: BoundedBytes::new(vec![tag as u8]).expect("bounded value"),
        }
    }

    #[test]
    fn ext_list_supports_borrowed_and_owned_iteration() {
        let list = ExtList::try_from(vec![entry(1), entry(2)]).expect("ascending tags");
        assert_eq!(list.as_ref().len(), 2);
        assert_eq!((&list).into_iter().count(), 2);
        let entries: Vec<_> = list.into_iter().collect();
        assert_eq!(entries.len(), 2);
    }
}
