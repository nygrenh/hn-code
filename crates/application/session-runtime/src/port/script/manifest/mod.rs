//! The canonical store manifest of one branch.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet};

use agent::{MAX_STORE_VALUE_BYTES, StoreKey};
use serde_json::Value;

pub(super) const MAX_BYTES: usize = 1024 * 1024;
const MAX_DEPTH: usize = 64;
/// JSON levels of one value, below serde_json's own limit once inside the manifest.
const MAX_NESTING: usize = 120;
const MAX_INTEGER: u64 = 9_007_199_254_740_991;

/// The branch store: canonical bytes per key, with their encoded size.
#[derive(Clone)]
pub(super) struct Manifest {
    values: BTreeMap<String, Vec<u8>>,
    /// Bytes of [`Self::encode`].
    size: usize,
}

impl Default for Manifest {
    fn default() -> Self {
        Self {
            values: BTreeMap::new(),
            size: 2,
        }
    }
}

impl Manifest {
    /// Decodes and fully validates a stored manifest.
    pub(super) fn decode(bytes: &[u8]) -> Result<Self, agent::Error> {
        if bytes.len() > MAX_BYTES {
            return Err(over("store manifest", bytes.len(), MAX_BYTES));
        }
        let Value::Object(values) = parse(bytes)? else {
            return Err(invalid("store manifest is not an object"));
        };
        let mut manifest = Self::default();
        for (key, value) in values {
            validate_value(&value, 0, 0)?;
            manifest.put(&StoreKey::try_new(key)?, encoded(&value)?)?;
        }
        if manifest.encode()? != bytes {
            return Err(invalid("store manifest is not canonical"));
        }
        Ok(manifest)
    }

    /// The canonical encoding: sorted keys, no whitespace.
    pub(super) fn encode(&self) -> Result<Vec<u8>, agent::Error> {
        let mut bytes = Vec::with_capacity(self.size);
        bytes.push(b'{');
        for (key, value) in &self.values {
            if bytes.len() > 1 {
                bytes.push(b',');
            }
            bytes.extend_from_slice(&encoded(&Value::from(key.as_str()))?);
            bytes.push(b':');
            bytes.extend_from_slice(value);
        }
        bytes.push(b'}');
        Ok(bytes)
    }

    pub(super) fn get(&self, key: &StoreKey) -> Option<&[u8]> {
        self.values.get(key.as_str()).map(Vec::as_slice)
    }

    /// Validates and stores `value`; returns whether the map changed. Unchanged on error.
    pub(super) fn set(&mut self, key: &StoreKey, value: &[u8]) -> Result<bool, agent::Error> {
        if self.get(key) == Some(value) {
            return Ok(false);
        }
        if value.len() > MAX_STORE_VALUE_BYTES {
            return Err(over("store value", value.len(), MAX_STORE_VALUE_BYTES));
        }
        let parsed = parse(value)?;
        validate_value(&parsed, 0, 0)?;
        let canonical = encoded(&parsed)?;
        if canonical != value {
            return Err(invalid("store value is not canonical"));
        }
        self.put(key, canonical)?;
        Ok(true)
    }

    /// Removes `key`; returns whether it was present.
    pub(super) fn delete(&mut self, key: &StoreKey) -> Result<bool, agent::Error> {
        let Some(old) = self.get(key).map(<[u8]>::len) else {
            return Ok(false);
        };
        let comma = usize::from(self.values.len() > 1);
        self.size -= encoded(&Value::from(key.as_str()))?.len() + 1 + old + comma;
        self.values.remove(key.as_str());
        Ok(true)
    }

    fn put(&mut self, key: &StoreKey, value: Vec<u8>) -> Result<(), agent::Error> {
        if value.len() > MAX_STORE_VALUE_BYTES {
            return Err(over("store value", value.len(), MAX_STORE_VALUE_BYTES));
        }
        let size = match self.get(key) {
            Some(old) => self.size - old.len() + value.len(),
            None => {
                let comma = usize::from(!self.values.is_empty());
                self.size + comma + encoded(&Value::from(key.as_str()))?.len() + 1 + value.len()
            }
        };
        if size > MAX_BYTES {
            return Err(over("store manifest", size, MAX_BYTES));
        }
        self.size = size;
        self.values.insert(key.as_str().to_owned(), value);
        Ok(())
    }
}

fn parse(bytes: &[u8]) -> Result<Value, agent::Error> {
    serde_json::from_slice(bytes).map_err(|source| {
        agent::Error::new_with_source(
            agent::ErrorKind::InvalidRequest,
            "store data is not valid json",
            Some(Box::new(source)),
        )
    })
}

fn encoded(value: &Value) -> Result<Vec<u8>, agent::Error> {
    serde_json::to_vec(value).map_err(|source| {
        agent::Error::new_with_source(
            agent::ErrorKind::InvalidRequest,
            "store encoding failed",
            Some(Box::new(source)),
        )
    })
}

/// A cap error with the limit, the measured size and what to do instead.
fn over(what: &str, actual: usize, limit: usize) -> agent::Error {
    invalid(format!(
        "{what} is {actual} bytes, over the {limit} byte limit; store a smaller summary \
         or write a workspace file"
    ))
}

fn validate_value(value: &Value, depth: usize, nesting: usize) -> Result<(), agent::Error> {
    if depth >= MAX_DEPTH || nesting >= MAX_NESTING {
        return Err(invalid("store value exceeds depth limit"));
    }
    match value {
        Value::Null | Value::Bool(_) | Value::String(_) => Ok(()),
        Value::Number(number) => {
            let valid = if let Some(value) = number.as_i64() {
                value.unsigned_abs() <= MAX_INTEGER
            } else if let Some(value) = number.as_u64() {
                value <= MAX_INTEGER
            } else {
                number.as_f64().is_some_and(f64::is_finite)
            };
            if valid {
                Ok(())
            } else {
                Err(invalid("store number is out of range"))
            }
        }
        Value::Object(object) if object.len() == 1 => {
            if let Some(Value::Array(items)) = object.get("list") {
                for item in items {
                    validate_value(item, depth + 1, nesting + 2)?;
                }
                return Ok(());
            }
            if let Some(Value::Array(items)) = object.get("dict") {
                let mut keys = BTreeSet::new();
                for item in items {
                    let Some(pair) = item.as_array() else {
                        return Err(invalid("invalid store dictionary pair"));
                    };
                    let [Value::String(key), item] = pair.as_slice() else {
                        return Err(invalid("invalid store dictionary pair"));
                    };
                    if !keys.insert(key) {
                        return Err(invalid("duplicate store dictionary key"));
                    }
                    validate_value(item, depth + 1, nesting + 3)?;
                }
                return Ok(());
            }
            Err(invalid("unknown store value tag"))
        }
        _ => Err(invalid("invalid store value")),
    }
}

fn invalid(message: impl Into<String>) -> agent::Error {
    agent::Error::new(agent::ErrorKind::InvalidRequest, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str) -> StoreKey {
        StoreKey::try_new(name).expect("key")
    }

    #[test]
    fn canonical_values_are_typed_and_dictionary_order_is_preserved() {
        let bytes = br#"{"fixture":{"dict":[["b",true],["a",{"list":[1,1.0,null]}]]}}"#;
        let values = Manifest::decode(bytes).expect("canonical manifest");
        assert_eq!(values.encode().expect("encoding"), bytes);
        for invalid in [
            br#"{"fixture":[1]}"#.as_slice(),
            br#"{"fixture":{"dict":[["a",1],["a",2]]}}"#,
            br#"{"fixture":9007199254740992}"#,
            br#"{"fixture":1,"fixture":2}"#,
            br#"{"fixture": 1}"#,
            br#"{"b":1,"a":2}"#,
        ] {
            assert!(Manifest::decode(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn floats_re_encode_to_their_own_bytes() {
        let mut manifest = Manifest::default();
        let mut bits = 0x3ff0_0000_0000_0001_u64;
        for _ in 0..5_000 {
            bits = bits.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let float = f64::from_bits(bits);
            if !float.is_finite() {
                continue;
            }
            let value = serde_json::to_vec(&float).expect("float");
            manifest
                .set(&key("float"), &value)
                .expect("canonical float");
        }
    }

    #[test]
    fn the_tracked_size_is_the_encoded_size_and_the_last_delete_leaves_an_empty_map() {
        let mut manifest = Manifest::default();
        let sized = |manifest: &Manifest| {
            let bytes = manifest.encode().expect("encoding");
            assert_eq!(bytes.len(), manifest.size);
            assert_eq!(Manifest::decode(&bytes).expect("decodes").size, bytes.len());
        };
        for (name, value) in [("å\"", "\"ü\""), ("b", "null"), ("å\"", "1"), ("c", "true")] {
            assert!(manifest.set(&key(name), value.as_bytes()).expect("set"));
            sized(&manifest);
        }
        assert!(!manifest.set(&key("b"), b"null").expect("same value"));
        assert_eq!(manifest.get(&key("b")), Some(b"null".as_slice()));
        for name in ["b", "å\"", "c"] {
            assert!(manifest.delete(&key(name)).expect("delete"));
            assert!(!manifest.delete(&key(name)).expect("absent"));
            sized(&manifest);
        }
        assert_eq!(manifest.encode().expect("encoding"), b"{}");
    }

    #[test]
    fn a_manifest_over_its_cap_is_refused_with_limit_and_size_and_stays_unchanged() {
        let mut manifest = Manifest::default();
        let value = serde_json::to_vec(&"x".repeat(MAX_STORE_VALUE_BYTES - 2)).expect("value");
        for index in 0..3 {
            manifest
                .set(&key(&format!("k{index}")), &value)
                .expect("fits");
        }
        let before = manifest.size;
        let error = manifest.set(&key("k3"), &value).expect_err("over the cap");
        assert!(error.message().contains(&MAX_BYTES.to_string()), "{error}");
        assert!(error.message().contains("workspace file"), "{error}");
        assert_eq!((manifest.size, manifest.get(&key("k3"))), (before, None));
    }

    #[test]
    fn every_accepted_nesting_reads_back_from_the_manifest() {
        for (open, close) in [("{\"list\":[", "]}"), ("{\"dict\":[[\"k\",", "]]}")] {
            let mut accepted = 0;
            for depth in 0..100 {
                let value = format!("{}1{}", open.repeat(depth), close.repeat(depth));
                let mut manifest = Manifest::default();
                if manifest.set(&key("deep"), value.as_bytes()).is_ok() {
                    accepted += 1;
                    let bytes = manifest.encode().expect("encoding");
                    Manifest::decode(&bytes).expect("an accepted value reads back");
                }
            }
            assert!((40..100).contains(&accepted), "{accepted}");
        }
    }
}
