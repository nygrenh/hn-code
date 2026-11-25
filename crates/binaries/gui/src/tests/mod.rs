//! Unit tests of the GUI's pure modules and shell state.
#![expect(
    clippy::indexing_slicing,
    clippy::float_cmp,
    reason = "test fixtures assert their setup invariants by panicking"
)]
use crate::prelude::*;

mod catalog;
mod dock;
mod live;
mod prefs;
mod shell;
mod smoke;
mod units;

#[test]
fn window_title_is_tau() {
    assert_eq!(crate::app::TITLE, "Tau");
}

#[test]
fn error_macro_preserves_kind() {
    assert_eq!(
        gui_err!(Window, "window could not be opened").kind(),
        ErrorKind::Window
    );
}
