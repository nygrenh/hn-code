#![forbid(unsafe_code)]

use std::{backtrace::Backtrace, panic::Location};

pub type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

pub trait TauError: std::error::Error + Send + Sync + 'static {
    type Kind: std::fmt::Debug + Send + Sync + 'static;

    fn kind(&self) -> &Self::Kind;
    fn message(&self) -> &str;
    fn location(&self) -> &'static Location<'static>;
    fn backtrace(&self) -> &Backtrace;
}

#[macro_export]
macro_rules! define_error {
    ($error:ident, $kind:ident { $( $variant:ident ),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, Eq, PartialEq)]
        pub enum $kind { $( $variant ),+ }

        #[derive(Debug)]
        pub struct $error {
            kind: $kind,
            message: String,
            source: Option<$crate::BoxError>,
            location: &'static ::std::panic::Location<'static>,
            backtrace: ::std::backtrace::Backtrace,
        }

        impl $error {
            #[track_caller]
            pub fn new(kind: $kind, message: impl Into<String>) -> Self {
                Self::new_with_source(kind, message, None)
            }

            #[track_caller]
            pub fn new_with_source(
                kind: $kind,
                message: impl Into<String>,
                source: Option<$crate::BoxError>,
            ) -> Self {
                Self {
                    kind,
                    message: message.into(),
                    source,
                    location: ::std::panic::Location::caller(),
                    backtrace: ::std::backtrace::Backtrace::capture(),
                }
            }

            pub fn kind(&self) -> $kind { self.kind }
            pub fn message(&self) -> &str { &self.message }
            pub fn into_source(self) -> $crate::BoxError { Box::new(self) }
        }

        impl ::std::fmt::Display for $error {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                write!(formatter, "{:?}: {}", self.kind, self.message)
            }
        }

        impl ::std::error::Error for $error {
            fn source(&self) -> Option<&(dyn ::std::error::Error + 'static)> {
                self.source.as_deref().map(|source| source as &(dyn ::std::error::Error + 'static))
            }
        }

        impl $crate::TauError for $error {
            type Kind = $kind;
            fn kind(&self) -> &Self::Kind { &self.kind }
            fn message(&self) -> &str { &self.message }
            fn location(&self) -> &'static ::std::panic::Location<'static> { self.location }
            fn backtrace(&self) -> &::std::backtrace::Backtrace { &self.backtrace }
        }
    };
}

pub mod prelude {
    pub use crate::{BoxError, TauError};
}

pub mod re_exports {
    pub use crate::{BoxError, TauError};
}
