//! Crate-internal declaration macros, in textual scope for every module.
//!
//! They name `Validate`, `Error` and `Kind` unqualified so each caller's
//! prelude import resolves them.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module only declares macros"
)]
use crate::prelude::*;

/// Implements [`Validate`] as a no-op for types without bounded fields.
macro_rules! no_bounds {
    ($($ty:ty),+ $(,)?) => {
        // Unqualified so the caller's prelude import is used.
        $(impl Validate for $ty {
            fn validate(&self) -> Result<(), Error> {
                Ok(())
            }
        })+
    };
}

/// Declares a named open code: a `u16` whose unknown values are preserved.
macro_rules! open_code {
    ($(#[$meta:meta])* $name:ident { $($konst:ident = $value:literal => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        ///
        /// Unknown values are kept and render as `unknown (n)` (S3-2 §6.2).
        #[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd, ::serde::Serialize, ::serde::Deserialize)]
        pub struct $name(u16);

        impl $name {
            $(
                #[doc = concat!("`", $text, "`")]
                pub const $konst: Self = Self($value);
            )+

            /// Wraps a raw code, known or not.
            pub const fn new(code: u16) -> Self {
                Self(code)
            }

            /// Returns the raw code.
            pub const fn get(self) -> u16 {
                self.0
            }

            /// The registry name, or `None` for an unknown code.
            pub const fn name(self) -> Option<&'static str> {
                match self.0 {
                    $($value => Some($text),)+
                    _ => None,
                }
            }
        }

        impl From<u16> for $name {
            fn from(code: u16) -> Self {
                Self(code)
            }
        }

        impl From<$name> for u16 {
            fn from(code: $name) -> Self {
                code.0
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                match self.name() {
                    Some(name) => formatter.write_str(name),
                    None => write!(formatter, "unknown ({})", self.0),
                }
            }
        }

        impl ::std::fmt::Debug for $name {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                write!(formatter, "{}({self})", stringify!($name))
            }
        }

        no_bounds!($name);
    };
}

/// Implements [`WireBody`] for DTOs.
macro_rules! wire_body {
    ($($ty:ident => $kind:ident),+ $(,)?) => {
        $(impl WireBody for $ty {
            const KIND: Kind = Kind::$kind;
        })+
    };
}
