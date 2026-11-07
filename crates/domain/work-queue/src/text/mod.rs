//! Generators for closed text enums and bounded text newtypes.
use crate::prelude::*;

/// Generates a closed enum whose storage text is frozen in `as_str`.
macro_rules! text_enum {
    (
        $(#[$meta:meta])*
        $name:ident, $field:literal {
            $( $(#[$variant_meta:meta])* $variant:ident = $text:literal ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum $name {
            $( $(#[$variant_meta])* $variant ),+
        }

        impl $name {
            /// Every variant.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// Returns the frozen storage text.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                formatter.write_str(self.as_str())
            }
        }

        impl ::std::str::FromStr for $name {
            type Err = $crate::Error;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                match text {
                    $($text => Ok(Self::$variant),)+
                    _ => Err($crate::text::invalid_value($field)),
                }
            }
        }
    };
}

/// Generates a validated text newtype whose `Debug` shows only the byte length.
macro_rules! bounded_text {
    (
        $(#[$meta:meta])*
        $name:ident, $field:literal, $min:expr, $max:expr $(, $check:path)?
    ) => {
        $(#[$meta])*
        #[derive(Clone, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(String);

        impl $name {
            /// Largest accepted length in bytes.
            pub const MAX_BYTES: usize = $max;

            /// Validates `text`.
            ///
            /// # Errors
            ///
            /// Returns `ErrorKind::InvalidValue` when `text` breaks the type's bounds.
            pub fn new(text: impl Into<String>) -> Result<Self, $crate::Error> {
                let text = text.into();
                let valid = ($min..=$max).contains(&text.len()) $(&& $check(&text))?;
                if valid {
                    Ok(Self(text))
                } else {
                    Err($crate::text::invalid_value($field))
                }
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

        impl TryFrom<String> for $name {
            type Error = $crate::Error;

            fn try_from(text: String) -> Result<Self, Self::Error> {
                Self::new(text)
            }
        }

        impl TryFrom<&str> for $name {
            type Error = $crate::Error;

            fn try_from(text: &str) -> Result<Self, Self::Error> {
                Self::new(text)
            }
        }

        impl ::std::fmt::Debug for $name {
            // User text may hold secrets, so only its size is shown.
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                write!(formatter, concat!(stringify!($name), "({} bytes)"), self.0.len())
            }
        }
    };
}

/// Builds the error for a value outside its domain.
pub(crate) fn invalid_value(field: &'static str) -> Error {
    work_queue_err!(InvalidValue { field }, format!("invalid {field}"))
}
