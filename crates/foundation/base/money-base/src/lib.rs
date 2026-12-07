//! hn-code's money unit.
//!
//! [`PicoUsd`] is a non-negative amount in whole 10⁻¹² USD in a `u64`, the one
//! owner of money values. [`Price`] is a provider per-unit price, which may be
//! free or dynamic. Both parse from provider decimal text such as OpenRouter's
//! `pricing` strings.
//!
//! ```
//! use hn_code_money_base::{PicoUsd, Price};
//!
//! # fn main() -> Result<(), hn_code_money_base::Error> {
//! let price: Price = "0.0000025".parse()?;
//! assert_eq!(price, Price::Fixed(PicoUsd::from_pico(2_500_000)));
//! assert_eq!("-1".parse::<Price>()?, Price::Dynamic);
//! assert_eq!(PicoUsd::from_pico(1_500_000_000_000).to_string(), "1.5");
//! # Ok(())
//! # }
//! ```
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    money_err {
        InvalidFormat,
        Negative,
        OutOfRange,
        TooLong
    }
);

pub use decimal::MAX_DECIMAL_BYTES;
pub use pico_usd::PicoUsd;
pub use price::Price;

mod decimal;
mod pico_usd;
mod price;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
