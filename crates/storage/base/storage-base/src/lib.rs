#![forbid(unsafe_code)]

//! Dependency boundary for storage crates.
//!
//! This crate intentionally exposes no database driver, pool, row, or
//! migration types. SQLite adapters own those implementation details and
//! expose validated domain-level constructors instead.

pub mod prelude;

pub mod re_exports;
