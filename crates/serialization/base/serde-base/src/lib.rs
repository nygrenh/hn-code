//! Reserved package for the removed Serde facade.
//!
//! Tau wire DTO and codec crates depend on Serde directly at their explicit
//! format boundary. This package intentionally exports no upstream Serde
//! types, traits, or modules.

#![forbid(unsafe_code)]
