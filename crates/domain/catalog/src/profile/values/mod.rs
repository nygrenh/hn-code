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

bounded_param!(
    /// Upper bound on a model reply.
    MaxOutputTokens,
    u32,
    "max_output_tokens",
    1,
    1_048_576
);
bounded_param!(
    /// The size of a model's context window.
    ContextWindowTokens,
    u32,
    "context_window_tokens",
    1,
    16_777_216
);
named_enum!(
    /// Where a profile's context window size came from.
    WindowSource,
    "context_window_source" {
        /// Typed by a person.
        User => "user",
        /// Taken from the provider's model catalogue.
        Catalogue => "catalogue",
        /// Reported by the model server.
        Server => "server",
    }
);

/// A model's context window and where its size came from.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ContextWindow {
    /// Its size.
    pub tokens: ContextWindowTokens,
    /// Where the size came from.
    pub source: WindowSource,
}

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
    pub fn belongs_to(&self, profile: ProfileId) -> bool {
        let prefix = CREDENTIAL_PREFIX.to_string();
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
