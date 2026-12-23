//! Serde `with` helpers for foreign value types without a Serde impl.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

/// `BlobDigest` as 32 raw bytes (rule E5).
pub(crate) mod blob_digest {
    use integrity_base::{BlobDigest, DIGEST_LEN};
    use serde::{Deserializer, Serializer};

    pub(crate) fn serialize<S>(digest: &BlobDigest, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serde_base::fixed_bytes::serialize(digest.as_bytes(), serializer)
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<BlobDigest, D::Error>
    where
        D: Deserializer<'de>,
    {
        serde_base::fixed_bytes::deserialize::<D, DIGEST_LEN>(deserializer).map(BlobDigest::from)
    }
}

/// `Option<EnvironmentIdentity>` as an optional list of 32 raw bytes.
pub(crate) mod option_environment {
    use integrity_base::{DIGEST_LEN, EnvironmentIdentity};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    struct Bytes(#[serde(with = "serde_base::fixed_bytes")] [u8; DIGEST_LEN]);

    pub(crate) fn serialize<S>(
        value: &Option<EnvironmentIdentity>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        value
            .map(|identity| Bytes(identity.into_bytes()))
            .serialize(serializer)
    }

    pub(crate) fn deserialize<'de, D>(
        deserializer: D,
    ) -> Result<Option<EnvironmentIdentity>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(Option::<Bytes>::deserialize(deserializer)?
            .map(|bytes| EnvironmentIdentity::from_bytes(bytes.0)))
    }
}

/// `Option<Timestamp>` as `Option<i64>` Unix milliseconds (zigzag varint).
pub(crate) mod option_timestamp {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
    use time_base::Timestamp;

    pub(crate) fn serialize<S>(value: &Option<Timestamp>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        value.map(Timestamp::unix_millis).serialize(serializer)
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<Option<Timestamp>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Option::<i64>::deserialize(deserializer)?
            .map(Timestamp::from_unix_millis)
            .transpose()
            .map_err(de::Error::custom)
    }
}

/// `Option<PicoUsd>` as `Option<u64>` picodollars.
pub(crate) mod option_pico_usd {
    use money_base::PicoUsd;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub(crate) fn serialize<S>(value: &Option<PicoUsd>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        value.map(PicoUsd::as_pico).serialize(serializer)
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<Option<PicoUsd>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(Option::<u64>::deserialize(deserializer)?.map(PicoUsd::from_pico))
    }
}
