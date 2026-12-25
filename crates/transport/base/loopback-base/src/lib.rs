//! Loopback addresses for test fixtures; only a dev-dependency.
//!
//! A port the system handed out may go to any other program once it is free. A fixture that
//! binds an address again, or needs it to stay unanswered, takes it from [`free_address`].
//!
//! ```
//! let address = hn_code_loopback_base::free_address().expect("a free port");
//! let listener = std::net::TcpListener::bind(address).expect("still free");
//! assert_eq!(listener.local_addr().expect("bound"), address);
//! ```
#![forbid(unsafe_code)]

pub use address::free_address;

mod address;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
