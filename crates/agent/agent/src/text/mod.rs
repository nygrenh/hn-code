#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

/// Whether `text` is a non-empty single-line label of at most `max` bytes.
pub(crate) fn is_label(text: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && !text.chars().any(char::is_control)
}

/// Implements a provider-reported label newtype `$name(String)` bounded by `$max` bytes.
macro_rules! label_newtype {
    ($name:ident, $max:ident, $message:literal) => {
        impl $name {
            /// Validates a name taken from a provider response.
            ///
            /// # Errors
            ///
            /// Returns [`ErrorKind::InvalidResponse`] when the name is empty,
            /// contains a control character or exceeds its byte bound. No side
            /// effects.
            pub fn try_new(name: impl Into<String>) -> Result<Self, Error> {
                let name = name.into();
                if $crate::text::is_label(&name, $max) {
                    Ok(Self(name))
                } else {
                    Err(agent_err!(InvalidResponse, $message))
                }
            }

            /// Borrows the name.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl ::std::fmt::Debug for $name {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                ::std::fmt::Debug::fmt(&self.0, formatter)
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                ::std::fmt::Display::fmt(&self.0, formatter)
            }
        }
    };
}
