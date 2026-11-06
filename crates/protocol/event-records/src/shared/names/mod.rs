//! Validated text values: media types, attachment names, git revisions.
use crate::prelude::*;

/// Defines a text newtype validated on construction and decode.
///
/// Contract: `$validate(&str) -> Result<(), &'static str>` returns the reason
/// a value is rejected; the newtype is always valid.
macro_rules! validated_text {
    ($(#[$meta:meta])* $name:ident, $field:literal, $validate:path) => {
        $(#[$meta])*
        #[derive(Clone, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(String);

        impl $name {
            /// Wraps `text` if it is valid.
            ///
            /// # Errors
            ///
            /// Returns [`ErrorKind::InvalidField`] for an invalid value.
            pub fn new(text: impl Into<String>) -> Result<Self, Error> {
                let text = text.into();
                $validate(&text)
                    .map_err(|reason| records_err!(InvalidField { field: $field }, reason))?;
                Ok(Self(text))
            }

            /// Borrows the text.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<&str> for $name {
            type Error = Error;

            fn try_from(text: &str) -> Result<Self, Error> {
                Self::new(text)
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                formatter.write_str(&self.0)
            }
        }

        impl ::std::fmt::Debug for $name {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                write!(formatter, "{}({:?})", stringify!($name), self.0)
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: ::serde::Serializer,
            {
                serializer.serialize_str(&self.0)
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: ::serde::Deserializer<'de>,
            {
                let text = <String as ::serde::Deserialize>::deserialize(deserializer)?;
                $validate(&text).map_err(<D::Error as ::serde::de::Error>::custom)?;
                Ok(Self(text))
            }
        }

        impl $crate::check::Check for $name {
            fn check(&self, _mode: $crate::check::CheckMode) -> Result<(), Error> {
                Ok(())
            }
        }
    };
}

validated_text!(
    /// A `type/subtype` media type of 3 to 127 bytes (RFC 6838 name chars).
    MediaType,
    "media_type",
    validate_media_type
);

validated_text!(
    /// An attachment file name of 1 to 255 bytes without `/` or NUL.
    AttachmentName,
    "name",
    validate_attachment_name
);

validated_text!(
    /// A git object id: 40 or 64 lowercase hex digits.
    GitRev,
    "git_rev",
    validate_git_rev
);

fn validate_media_type(text: &str) -> Result<(), &'static str> {
    if !(3..=127).contains(&text.len()) {
        return Err("media type must be 3 to 127 bytes");
    }
    let mut parts = text.split('/');
    let valid = matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(kind), Some(subtype), None) if is_type_name(kind) && is_type_name(subtype)
    );
    if valid {
        Ok(())
    } else {
        Err("media type must be type/subtype")
    }
}

fn is_type_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&byte))
}

fn validate_attachment_name(text: &str) -> Result<(), &'static str> {
    if !(1..=255).contains(&text.len()) {
        return Err("attachment name must be 1 to 255 bytes");
    }
    if text.contains(['/', '\0']) {
        return Err("attachment name must not contain / or nul");
    }
    Ok(())
}

fn validate_git_rev(text: &str) -> Result<(), &'static str> {
    let hex = text
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if matches!(text.len(), 40 | 64) && hex {
        Ok(())
    } else {
        Err("git revision must be 40 or 64 lowercase hex digits")
    }
}
