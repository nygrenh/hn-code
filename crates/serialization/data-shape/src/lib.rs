//! Short descriptions of data of unknown form: fields, types, kinds of lines and odd values.
//!
//! [`describe_text`] takes any text, [`describe_value`] any structured value that implements
//! [`ValueRef`]. Both read everything if it fits fixed work limits. Larger data is sampled at the
//! start, the end and evenly between, and the description says how much was read.
//!
//! ```
//! use hn_code_data_shape::{Mode, describe_text};
//!
//! # fn main() -> Result<(), hn_code_data_shape::Error> {
//! let text = "took 5ms\ntook 7ms\ntook 1.2s\n";
//! let shape = describe_text(text, Mode::Full, &mut || false)?;
//! assert!(shape.as_str().contains("took <2x #ms | 1x #.#s>"));
//! # Ok(())
//! # }
//! ```
//!
//! # Limits
//!
//! Limits count bytes and values, never time, so equal input gives equal output on every
//! machine. Memory is bounded too: distinct patterns, fields and values are held up to fixed
//! numbers, and JSON is read as a stream. No recursion depends on the input.
//!
//! In sampled descriptions a count such as `12+x` means at least 12. Rows that were not read in
//! detail are still checked for unusual punctuation, units and types where that fits the limits;
//! the description says whether it did. A rare word in an ordinary-looking row can be missed.
//!
//! # Structure mode
//!
//! [`Mode::Structure`] is for descriptions that nobody asked for. It never shows samples, text
//! values from JSON, tables or structured values, or words that differ between lines, which
//! become `*`. It never shows a number from the data either: digits become `#`, and fields have no
//! lowest and highest number. The numbers it shows are counts, lengths and line positions. What it
//! does show is taken from the data in these cases:
//!
//! - Field names, unless they look like data. A dict with such a key, or one that looks like a
//!   map from its size and values, shows only how many keys it has. A short word used as a key
//!   in a small dict cannot be told from a field name and is shown.
//! - Table column names, if the first line reads like a header over at least 20 rows and some
//!   column holds numbers.
//! - The same `name=` label on at least 20 lines of one pattern. Every other word is hidden.
//! - Punctuation around hidden words, lengths, and a fixed list of units, log levels and
//!   results such as `ms`, `error` and `ok`.
//!
//! # Output
//!
//! Descriptions are data, not instructions, however they read. Control characters, line breaks,
//! and characters that hide or reorder text are escaped, also in field names, and no line starts
//! with text from the data. Never treat a description as written by the host.
#![forbid(unsafe_code)]

error_base::define_error!(Error, ErrorKind, shape_err { Cancelled });

pub use budget::{CHECK_INTERVAL, Work};
pub use describe::{describe_text, describe_value};
pub use output::{Description, FULL_BYTES, Mode, STRUCTURE_BYTES};
pub use value::{Node, ValueRef};

mod budget;
mod describe;
mod form;
mod json;
mod output;
mod patterns;
mod shapes;
mod signature;
mod table;
mod tally;
mod text;
mod value;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
