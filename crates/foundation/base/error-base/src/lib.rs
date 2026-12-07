#![forbid(unsafe_code)]

use std::{backtrace::Backtrace, fmt, panic::Location, sync::Arc};

pub type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

/// Dependency-neutral diagnostic information carried by a hn-code error.
///
/// Span diagnostics can be implemented by an observability crate without
/// making this foundational crate depend on a tracing implementation.
pub trait DiagnosticContext: fmt::Debug + Send + Sync + 'static {}

/// Captured diagnostics for an error.
#[derive(Clone, Debug, Default)]
pub struct ErrorContext {
    location: Option<&'static Location<'static>>,
    backtrace: Option<Arc<Backtrace>>,
    span: Option<Arc<dyn DiagnosticContext>>,
}

impl ErrorContext {
    #[track_caller]
    pub fn capture() -> Self {
        Self::with_location(Location::caller())
    }

    pub fn with_location(location: &'static Location<'static>) -> Self {
        Self {
            location: Some(location),
            backtrace: capture_backtrace(),
            span: None,
        }
    }

    pub fn with_traces(
        backtrace: Option<Arc<Backtrace>>,
        span: Option<Arc<dyn DiagnosticContext>>,
    ) -> Self {
        Self {
            location: None,
            backtrace,
            span,
        }
    }

    pub fn with_traces_and_location(
        backtrace: Option<Arc<Backtrace>>,
        span: Option<Arc<dyn DiagnosticContext>>,
        location: Option<&'static Location<'static>>,
    ) -> Self {
        Self {
            location,
            backtrace,
            span,
        }
    }

    pub fn location(&self) -> Option<&'static Location<'static>> {
        self.location
    }

    pub fn backtrace(&self) -> Option<&Backtrace> {
        self.backtrace.as_deref()
    }

    pub fn span(&self) -> Option<&dyn DiagnosticContext> {
        self.span.as_deref()
    }

    pub fn backtrace_arc(&self) -> Option<Arc<Backtrace>> {
        self.backtrace.clone()
    }

    pub fn span_arc(&self) -> Option<Arc<dyn DiagnosticContext>> {
        self.span.clone()
    }
}

fn capture_backtrace() -> Option<Arc<Backtrace>> {
    let backtrace = Backtrace::capture();
    match backtrace.status() {
        std::backtrace::BacktraceStatus::Captured => Some(Arc::new(backtrace)),
        _ => None,
    }
}

pub trait HnCodeError: std::error::Error + Send + Sync + 'static {
    type Kind: fmt::Debug + Send + Sync + 'static;

    fn kind(&self) -> &Self::Kind;
    fn message(&self) -> &str;
    fn context(&self) -> &ErrorContext;

    fn new_with_traces_and_location(
        kind: Self::Kind,
        message: impl Into<String>,
        source: Option<BoxError>,
        backtrace: Option<Arc<Backtrace>>,
        span: Option<Arc<dyn DiagnosticContext>>,
        location: Option<&'static Location<'static>>,
    ) -> Self
    where
        Self: Sized;

    fn into_source(self) -> BoxError
    where
        Self: Sized,
    {
        Box::new(self)
    }
}

#[track_caller]
pub fn translate<From, To>(error: From, kind: To::Kind, message: impl Into<String>) -> To
where
    From: HnCodeError,
    To: HnCodeError,
{
    let context = error.context().clone();
    To::new_with_traces_and_location(
        kind,
        message,
        Some(error.into_source()),
        context.backtrace_arc(),
        context.span_arc(),
        Some(Location::caller()),
    )
}

/// Generates the public error type, machine-readable kind, and module-local
/// constructor macro used by hn-code crates.
///
/// This is an internal cross-crate generator, exported only so workspace
/// crates can invoke it from their crate roots. Invoke it at module scope:
/// the expansion emits items and a constructor macro in the invoking module.
/// An optional attribute immediately before the constructor name is applied
/// to the generated constructor macro.
/// The generated error and kind are intentionally public within that crate;
/// the constructor macro is local to the invoking module. This is not a
/// general-purpose user-facing item macro and does not accept arbitrary item
/// attributes or caller-selected visibility.
#[doc(hidden)]
#[macro_export]
macro_rules! define_error {
    (
        $error:ident,
        $kind:ident,
        $(#[$constructor_attribute:meta])?
        $constructor:ident {
            $(
                $variant:ident
                $( ( $( $tuple:ty ),* $(,)? ) )?
                $( { $( $field:ident : $field_type:ty ),* $(,)? } )?
            ),+ $(,)?
        }
    ) => {
        #[derive(Debug, Clone, Eq, PartialEq)]
        pub enum $kind {
            $(
                $variant
                $( ( $( $tuple ),* ) )?
                $( { $( $field : $field_type ),* } )?
            ),+
        }

        #[derive(Debug)]
        pub struct $error {
            kind: $kind,
            message: String,
            source: Option<$crate::BoxError>,
            context: $crate::ErrorContext,
        }

        #[expect(dead_code, reason = "the generated constructor may be unused in a downstream crate")]
        impl $error {
            #[track_caller]
            pub fn new(kind: $kind, message: impl Into<String>) -> Self {
                <Self as $crate::HnCodeError>::new_with_traces_and_location(
                    kind,
                    message,
                    None,
                    None,
                    None,
                    Some(::std::panic::Location::caller()),
                )
            }

            #[track_caller]
            pub fn new_with_source(
                kind: $kind,
                message: impl Into<String>,
                source: Option<$crate::BoxError>,
            ) -> Self {
                <Self as $crate::HnCodeError>::new_with_traces_and_location(
                    kind,
                    message,
                    source,
                    None,
                    None,
                    Some(::std::panic::Location::caller()),
                )
            }

            #[track_caller]
            pub fn new_with_context(
                kind: $kind,
                message: impl Into<String>,
                context: $crate::ErrorContext,
            ) -> Self {
                Self::new_with_source_and_context(kind, message, None, context)
            }

            #[track_caller]
            pub fn new_with_source_and_context(
                kind: $kind,
                message: impl Into<String>,
                source: Option<$crate::BoxError>,
                context: $crate::ErrorContext,
            ) -> Self {
                <Self as $crate::HnCodeError>::new_with_traces_and_location(
                    kind,
                    message,
                    source,
                    context.backtrace_arc(),
                    context.span_arc(),
                    Some(::std::panic::Location::caller()),
                )
            }

            #[track_caller]
            pub fn new_with_traces(
                kind: $kind,
                message: impl Into<String>,
                source: Option<$crate::BoxError>,
                backtrace: Option<::std::sync::Arc<::std::backtrace::Backtrace>>,
                span: Option<::std::sync::Arc<dyn $crate::DiagnosticContext>>,
            ) -> Self {
                <Self as $crate::HnCodeError>::new_with_traces_and_location(
                    kind,
                    message,
                    source,
                    backtrace,
                    span,
                    Some(::std::panic::Location::caller()),
                )
            }

            pub fn new_with_traces_and_location(
                kind: $kind,
                message: impl Into<String>,
                source: Option<$crate::BoxError>,
                backtrace: Option<::std::sync::Arc<::std::backtrace::Backtrace>>,
                span: Option<::std::sync::Arc<dyn $crate::DiagnosticContext>>,
                location: Option<&'static ::std::panic::Location<'static>>,
            ) -> Self {
                <Self as $crate::HnCodeError>::new_with_traces_and_location(
                    kind, message, source, backtrace, span, location,
                )
            }

            pub fn kind(&self) -> $kind { self.kind.clone() }
            pub fn message(&self) -> &str { &self.message }
            pub fn context(&self) -> &$crate::ErrorContext { &self.context }
            pub fn location(&self) -> Option<&'static ::std::panic::Location<'static>> {
                self.context.location()
            }
            pub fn backtrace(&self) -> Option<&::std::backtrace::Backtrace> {
                self.context.backtrace()
            }
            pub fn into_source(self) -> $crate::BoxError { Box::new(self) }
        }

        impl ::std::fmt::Display for $error {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                formatter.write_str(&self.message)
            }
        }

        impl ::std::error::Error for $error {
            fn source(&self) -> Option<&(dyn ::std::error::Error + 'static)> {
                self.source.as_deref().map(|source| source as &(dyn ::std::error::Error + 'static))
            }
        }

        impl $crate::HnCodeError for $error {
            type Kind = $kind;

            fn kind(&self) -> &Self::Kind { &self.kind }
            fn message(&self) -> &str { &self.message }
            fn context(&self) -> &$crate::ErrorContext { &self.context }

            fn new_with_traces_and_location(
                kind: Self::Kind,
                message: impl Into<String>,
                source: Option<$crate::BoxError>,
                backtrace: Option<::std::sync::Arc<::std::backtrace::Backtrace>>,
                span: Option<::std::sync::Arc<dyn $crate::DiagnosticContext>>,
                location: Option<&'static ::std::panic::Location<'static>>,
            ) -> Self {
                Self {
                    kind,
                    message: message.into(),
                    source,
                    context: $crate::ErrorContext::with_traces_and_location(
                        backtrace, span, location,
                    ),
                }
            }
        }

        $(#[$constructor_attribute])*
        #[doc(hidden)]
        macro_rules! $constructor {
            ($kind :: $qualified_variant:ident $qualified_payload:tt, $message:expr, $source:expr,) => {
                compile_error!("use the short error-kind variant syntax, without the ErrorKind:: prefix")
            };
            ($kind :: $qualified_variant:ident $qualified_payload:tt, $message:expr) => {
                compile_error!("use the short error-kind variant syntax, without the ErrorKind:: prefix")
            };
            ($kind :: $qualified_variant:ident, $message:expr, $source:expr,) => {
                compile_error!("use the short error-kind variant syntax, without the ErrorKind:: prefix")
            };
            ($kind :: $qualified_variant:ident, $message:expr, $source:expr) => {
                compile_error!("use the short error-kind variant syntax, without the ErrorKind:: prefix")
            };
            ($kind :: $qualified_variant:ident $qualified_payload:tt, $message:expr, $source:expr) => {
                compile_error!("use the short error-kind variant syntax, without the ErrorKind:: prefix")
            };
            ($input_variant:ident $payload:tt, $message:expr, $source:expr,) => {
                $error::new_with_source(
                    $kind::$input_variant $payload,
                    $message,
                    Some(::core::convert::Into::into($source)),
                )
            };
            ($input_variant:ident $payload:tt, $message:expr, $source:expr) => {
                $error::new_with_source(
                    $kind::$input_variant $payload,
                    $message,
                    Some(::core::convert::Into::into($source)),
                )
            };
            ($input_variant:ident $payload:tt, $message:expr,) => {
                $error::new($kind::$input_variant $payload, $message)
            };
            ($input_variant:ident $payload:tt, $message:expr) => {
                $error::new($kind::$input_variant $payload, $message)
            };
            ($input_variant:ident, $message:expr, $source:expr,) => {
                $error::new_with_source(
                    $kind::$input_variant,
                    $message,
                    Some(::core::convert::Into::into($source)),
                )
            };
            ($input_variant:ident, $message:expr, $source:expr) => {
                $error::new_with_source(
                    $kind::$input_variant,
                    $message,
                    Some(::core::convert::Into::into($source)),
                )
            };
            ($input_variant:ident, $message:expr,) => {
                $error::new($kind::$input_variant, $message)
            };
            ($input_variant:ident, $message:expr) => {
                $error::new($kind::$input_variant, $message)
            };
        }
    };
}

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;

    #[derive(Debug)]
    struct TestSpan;

    impl DiagnosticContext for TestSpan {}

    define_error! {
        TestError,
        TestKind,
        test_err {
            Internal,
            WithReason(String),
            WithField { field: &'static str },
        }
    }

    #[test]
    fn generated_macro_supports_all_variant_shapes() {
        let unit = test_err!(Internal, "unit");
        assert_eq!(unit.kind(), TestKind::Internal);
        assert_eq!(unit.to_string(), "unit");

        let tuple = test_err!(WithReason("reason".to_owned()), "tuple");
        assert_eq!(tuple.kind(), TestKind::WithReason("reason".to_owned()));
        assert_eq!(tuple.to_string(), "tuple");

        let tuple_with_source = test_err!(
            WithReason("reason".to_owned()),
            "tuple with source",
            std::io::Error::other("tuple source"),
        );
        assert_eq!(
            tuple_with_source.kind(),
            TestKind::WithReason("reason".to_owned())
        );
        assert_eq!(
            tuple_with_source
                .source()
                .expect("tuple source")
                .to_string(),
            "tuple source"
        );

        let struct_variant = test_err!(WithField { field: "name" }, "struct");
        assert_eq!(struct_variant.kind(), TestKind::WithField { field: "name" });

        let struct_with_source = test_err!(
            WithField { field: "name" },
            "struct with source",
            std::io::Error::other("struct source"),
        );
        assert_eq!(
            struct_with_source.kind(),
            TestKind::WithField { field: "name" }
        );
        assert_eq!(
            struct_with_source
                .source()
                .expect("struct source")
                .to_string(),
            "struct source"
        );
    }

    #[test]
    fn captures_call_location_and_preserves_source() {
        let source = std::io::Error::other("disk failed");
        let error = test_err!(Internal, "outer", source);

        assert_eq!(error.message(), "outer");
        assert_eq!(error.to_string(), "outer");
        assert!(!error.to_string().contains("Internal"));
        assert_eq!(error.source().expect("source").to_string(), "disk failed");
        assert_eq!(error.location().expect("location").file(), file!());
        assert!(error.location().expect("location").line() > 0);
    }

    #[test]
    fn generated_error_keeps_machine_kind_and_thread_safe_context() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<TestError>();
        assert_send_sync::<TestKind>();
        assert_send_sync::<ErrorContext>();

        let error = test_err!(WithField { field: "name" }, "safe message");
        assert_eq!(error.kind(), TestKind::WithField { field: "name" });
        assert_eq!(error.message(), "safe message");
        assert_eq!(error.to_string(), "safe message");
    }

    #[test]
    fn translation_preserves_context_and_source() {
        let source = test_err!(Internal, "inner");
        let context = ErrorContext::with_traces(None, Some(Arc::new(TestSpan)));
        let source = TestError::new_with_source_and_context(
            TestKind::Internal,
            "inner",
            Some(source.into_source()),
            context,
        );
        let translated = translate::<TestError, TestError>(
            source,
            TestKind::WithField {
                field: "translated",
            },
            "outer",
        );

        assert_eq!(
            translated.kind(),
            TestKind::WithField {
                field: "translated"
            }
        );
        assert_eq!(translated.source().expect("source").to_string(), "inner");
        assert!(translated.context().span().is_some());
        assert_eq!(translated.location().expect("location").file(), file!());
    }
}
