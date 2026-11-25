//! Generators for the crate's small validated value types.
use crate::prelude::*;

/// Generates a text newtype with a byte-length bound and an optional extra check.
macro_rules! text_newtype {
    ($(#[$meta:meta])* $name:ident, $field:literal, $min:expr, $max:expr $(, $check:path)?) => {
        $(#[$meta])*
        #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(String);

        impl $name {
            /// Largest accepted length in UTF-8 bytes.
            pub const MAX_BYTES: usize = $max;

            /// Returns the validated text.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                formatter.write_str(&self.0)
            }
        }

        impl TryFrom<String> for $name {
            type Error = crate::Error;

            fn try_from(value: String) -> Result<Self, crate::Error> {
                crate::macros::check_bounds(&value, $field, $min, $max)?;
                $($check(&value)?;)?
                Ok(Self(value))
            }
        }

        impl TryFrom<&str> for $name {
            type Error = crate::Error;

            fn try_from(value: &str) -> Result<Self, crate::Error> {
                Self::try_from(value.to_owned())
            }
        }
    };
}

/// Generates a copyable number newtype with an inclusive range check.
macro_rules! bounded_param {
    ($(#[$meta:meta])* $name:ident, $inner:ty, $field:literal, $min:expr, $max:expr) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name($inner);

        impl $name {
            /// Largest accepted value.
            pub const MAX: $inner = $max;

            /// Returns the value.
            #[must_use]
            pub const fn get(self) -> $inner {
                self.0
            }
        }

        impl TryFrom<$inner> for $name {
            type Error = crate::Error;

            fn try_from(value: $inner) -> Result<Self, crate::Error> {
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

/// Generates a closed enum with stable lowercase names for storage and providers.
macro_rules! named_enum {
    (
        $(#[$meta:meta])* $name:ident, $field:literal {
            $($(#[$vmeta:meta])* $variant:ident => $text:literal),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum $name {
            $($(#[$vmeta])* $variant),+
        }

        impl $name {
            /// Every variant, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// Returns the stable name.
            #[must_use]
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

        impl TryFrom<&str> for $name {
            type Error = crate::Error;

            fn try_from(value: &str) -> Result<Self, crate::Error> {
                match value {
                    $($text => Ok(Self::$variant),)+
                    _ => Err(catalog_err!(
                        Invalid { field: $field },
                        concat!($field, " is not a known name")
                    )),
                }
            }
        }
    };
}

/// Generates a counter stored as a non-negative SQLite `INTEGER`.
macro_rules! seq_newtype {
    ($(#[$meta:meta])* $name:ident, $field:literal, $min:expr) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(i64);

        impl $name {
            /// The smallest valid value.
            pub const MIN: Self = Self($min);

            /// Returns the value as stored in SQLite.
            #[must_use]
            pub const fn get(self) -> i64 {
                self.0
            }

            /// Returns the value as an unsigned wire or display number.
            #[must_use]
            pub const fn to_u64(self) -> u64 {
                self.0.unsigned_abs()
            }

            /// Returns the following value.
            ///
            /// # Errors
            ///
            /// Returns [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) when the counter is
            /// already at `i64::MAX`.
            pub fn next(self) -> Result<Self, crate::Error> {
                self.0.checked_add(1).map(Self).ok_or_else(|| {
                    catalog_err!(Invalid { field: $field }, "counter is exhausted")
                })
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                write!(formatter, "{}", self.0)
            }
        }

        impl TryFrom<i64> for $name {
            type Error = crate::Error;

            fn try_from(value: i64) -> Result<Self, crate::Error> {
                if value < $min {
                    return Err(catalog_err!(
                        Invalid { field: $field },
                        "counter is below its minimum"
                    ));
                }
                Ok(Self(value))
            }
        }

        impl TryFrom<u64> for $name {
            type Error = crate::Error;

            fn try_from(value: u64) -> Result<Self, crate::Error> {
                let value = i64::try_from(value).map_err(|source| {
                    catalog_err!(Invalid { field: $field }, "counter is out of range", source)
                })?;
                Self::try_from(value)
            }
        }
    };
}

/// Generates fixed-size bytes whose `Debug` never prints them and whose
/// equality does not exit at the first differing byte.
macro_rules! redacted_bytes {
    ($(#[$meta:meta])* $name:ident, $len:expr) => {
        $(#[$meta])*
        #[derive(Clone)]
        pub struct $name([u8; $len]);

        impl $name {
            /// Byte length of the value.
            pub const LEN: usize = $len;

            /// Wraps raw bytes.
            #[must_use]
            pub const fn from_bytes(bytes: [u8; $len]) -> Self {
                Self(bytes)
            }

            /// Returns the raw bytes. Callers must not log them.
            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; $len] {
                &self.0
            }
        }

        impl ::std::fmt::Debug for $name {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                formatter.write_str(concat!(stringify!($name), "(<redacted>)"))
            }
        }

        impl PartialEq for $name {
            fn eq(&self, other: &Self) -> bool {
                self.0
                    .iter()
                    .zip(other.0.iter())
                    .fold(0_u8, |difference, (left, right)| difference | (left ^ right))
                    == 0
            }
        }

        impl Eq for $name {}
    };
}

/// Checks a UTF-8 byte-length bound; S3-3 §0 requires it before the SQL backstop.
pub(crate) fn check_bounds(
    value: &str,
    field: &'static str,
    min: usize,
    max: usize,
) -> Result<(), Error> {
    if (min..=max).contains(&value.len()) {
        Ok(())
    } else {
        Err(catalog_err!(
            Invalid { field },
            format!("{field} is outside its {min}..={max} byte bound")
        ))
    }
}

/// Rejects NUL, which SQLite text, paths and git arguments cannot carry safely.
pub(crate) fn reject_nul(value: &str, field: &'static str) -> Result<(), Error> {
    if value.contains('\0') {
        Err(catalog_err!(
            Invalid { field },
            format!("{field} contains a nul byte")
        ))
    } else {
        Ok(())
    }
}
