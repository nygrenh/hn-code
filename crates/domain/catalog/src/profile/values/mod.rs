//! Validated model-profile values.
use crate::prelude::*;

const CREDENTIAL_PREFIX: &str = "provider-";
const PROFILE_ID_HEX_LEN: usize = 32;
const CREDENTIAL_VERSION_HEX_LEN: usize = 16;

text_newtype!(
    /// A profile's unique name.
    ProfileName,
    "profile_name",
    1,
    64
);
text_newtype!(
    /// The provider factory name. Format only: an unregistered kind makes a profile
    /// unusable, not corrupt.
    ProviderKind,
    "provider_kind",
    1,
    32,
    check_provider_kind
);
text_newtype!(
    /// The provider's model name.
    ModelName,
    "model",
    1,
    128
);
text_newtype!(
    /// A provider endpoint URL.
    BaseUrl,
    "base_url",
    1,
    2048,
    check_base_url
);
text_newtype!(
    /// The key-store alias of a provider secret. A reference, never the secret.
    CredentialRef,
    "credential_ref",
    1,
    58,
    check_credential_ref
);

macro_rules! bounded_param {
    ($(#[$meta:meta])* $name:ident, $inner:ty, $field:literal, $min:expr, $max:expr) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name($inner);

        impl $name {
            /// Returns the value.
            #[must_use]
            pub const fn get(self) -> $inner {
                self.0
            }
        }

        impl TryFrom<$inner> for $name {
            type Error = Error;

            fn try_from(value: $inner) -> Result<Self, Error> {
                if ($min..=$max).contains(&value) {
                    Ok(Self(value))
                } else {
                    Err(catalog_err!(
                        Invalid { field: $field },
                        concat!($field, " is out of range")
                    ))
                }
            }
        }
    };
}

bounded_param!(
    /// Upper bound on a model reply.
    MaxOutputTokens,
    u32,
    "max_output_tokens",
    1,
    1_048_576
);
bounded_param!(
    /// The model's context window.
    ContextWindowTokens,
    u32,
    "context_window_tokens",
    1,
    16_777_216
);
bounded_param!(
    /// Temperature in milli-units, so stored values compare exactly.
    TemperatureMilli,
    u16,
    "temperature_milli",
    0,
    2000
);

impl CredentialRef {
    /// Returns the first immutable alias for `profile`.
    #[must_use]
    pub fn for_profile(profile: ProfileId) -> Self {
        Self::for_profile_version(profile, 1)
    }

    /// Returns the immutable, versioned alias of `profile`'s secret.
    #[must_use]
    pub fn for_profile_version(profile: ProfileId, version: u64) -> Self {
        let hex: String = profile
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Self(format!("{CREDENTIAL_PREFIX}{hex}-{version:016x}"))
    }

    /// Returns whether this alias belongs to `profile`.
    #[must_use]
    pub fn belongs_to(self: &Self, profile: ProfileId) -> bool {
        let prefix = format!("{CREDENTIAL_PREFIX}");
        let expected = profile
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        self.0.starts_with(&format!("{prefix}{expected}-"))
    }
}

fn check_base_url(value: &str) -> Result<(), Error> {
    let host = value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"));
    match host {
        Some(host) if !host.is_empty() => Ok(()),
        _ => Err(catalog_err!(
            Invalid { field: "base_url" },
            "base url is not an http or https url"
        )),
    }
}

fn check_credential_ref(value: &str) -> Result<(), Error> {
    let valid = value.strip_prefix(CREDENTIAL_PREFIX).is_some_and(|rest| {
        let (profile, version) = rest.split_once('-').unwrap_or_default();
        profile.len() == PROFILE_ID_HEX_LEN
            && version.len() == CREDENTIAL_VERSION_HEX_LEN
            && profile
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            && version
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            && version != "0000000000000000"
    });
    if valid {
        Ok(())
    } else {
        Err(catalog_err!(
            Invalid {
                field: "credential_ref"
            },
            "credential reference does not name a provider key"
        ))
    }
}

fn check_provider_kind(value: &str) -> Result<(), Error> {
    if value.bytes().all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
    }) {
        Ok(())
    } else {
        Err(catalog_err!(
            Invalid {
                field: "provider_kind"
            },
            "provider kind has a character outside a-z, 0-9, _ and -"
        ))
    }
}
