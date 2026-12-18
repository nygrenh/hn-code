//! Unit tests of the GUI's pure modules and shell state.
#![expect(
    clippy::indexing_slicing,
    clippy::float_cmp,
    reason = "test fixtures assert their setup invariants by panicking"
)]
use crate::prelude::*;

mod catalog;
mod code_chunks;
mod device;
mod dock;
mod errors;
mod fonts;
mod labels;
mod live;
mod perf;
mod prefs;
mod prepared;
mod render;
pub(crate) mod shaping;
mod shell;
mod smoke;
mod units;
mod wizard;

/// The texts the app's window shows, for asserting inline messages.
pub(crate) fn shown(app: &crate::app::App) -> Vec<String> {
    let mut harness = render::harness::Harness::new(app.view(), 1400, 1000);
    harness.measure().text().map(str::to_owned).collect()
}

/// Whether some shown text contains `needle`.
pub(crate) fn shows(app: &crate::app::App, needle: &str) -> bool {
    shown(app).iter().any(|text| text.contains(needle))
}

#[test]
fn window_title_is_hn_code() {
    assert_eq!(crate::app::TITLE, "hn-code");
}

#[test]
fn error_macro_preserves_kind() {
    assert_eq!(
        gui_err!(Window, "window could not be opened").kind(),
        ErrorKind::Window
    );
}
