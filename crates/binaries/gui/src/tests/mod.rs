use crate::prelude::*;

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
