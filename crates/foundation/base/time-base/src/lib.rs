//! hn-code's UTC timestamp.
//!
//! [`Timestamp`] is whole Unix epoch milliseconds (UTC) in an `i64`, the form
//! stored in `*_at INTEGER` columns and event records (S3-3 §0, §4.1). Its range
//! is `1970-01-01T00:00:00.000Z ..= 9999-12-31T23:59:59.999Z`. Its one text form
//! is RFC 3339 with exactly millisecond precision and a `Z` suffix.
//!
//! ```
//! use hn_code_time_base::Timestamp;
//!
//! # fn main() -> Result<(), hn_code_time_base::Error> {
//! let at = Timestamp::from_unix_millis(1_793_968_496_789)?;
//! assert_eq!(at.to_string(), "2026-11-06T12:34:56.789Z");
//! assert_eq!("2026-11-06T12:34:56.789Z".parse::<Timestamp>()?, at);
//! # Ok(())
//! # }
//! ```
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    time_err {
        OutOfRange,
        InvalidFormat,
        Clock
    }
);

pub use timestamp::Timestamp;

mod civil;
mod timestamp;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
