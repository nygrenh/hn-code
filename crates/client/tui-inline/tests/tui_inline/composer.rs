//! Composer editing, layout and its rendering in the live region.
use hn_code_tui_inline::{Composer, ComposerAction, ComposerKey};

use crate::common::{Vt, terminal};

fn typed(text: &str) -> Composer {
    let mut composer = Composer::new();
    for ch in text.chars() {
        let key = if ch == '\n' {
            ComposerKey::Newline
        } else {
            ComposerKey::Char(ch)
        };
        composer.apply(key);
    }
    composer
}

#[test]
fn typing_newlines_and_submit_return_the_text_and_clear() {
    let mut composer = typed("first\nsecond");
    assert_eq!(composer.text(), "first\nsecond");
    assert_eq!(
        composer.apply(ComposerKey::Submit),
        ComposerAction::Submitted("first\nsecond".to_owned())
    );
    assert!(composer.is_empty());
    assert_eq!(composer.cursor(), 0);
}

#[test]
fn blank_input_does_not_submit() {
    let mut composer = typed("  \n ");
    assert_eq!(composer.apply(ComposerKey::Submit), ComposerAction::None);
    assert_eq!(composer.text(), "  \n ");
}

#[test]
fn cursor_moves_across_lines_and_multibyte_characters() {
    let mut composer = typed("ab漢\nx");
    composer.apply(ComposerKey::Up);
    assert_eq!(composer.cursor(), 1, "column 1 of the line above");
    composer.apply(ComposerKey::End);
    assert_eq!(composer.cursor(), "ab漢".len());
    composer.apply(ComposerKey::Backspace);
    assert_eq!(composer.text(), "ab\nx");
    composer.apply(ComposerKey::Home);
    composer.apply(ComposerKey::Delete);
    assert_eq!(composer.text(), "b\nx");
    composer.apply(ComposerKey::Down);
    composer.apply(ComposerKey::Right);
    assert_eq!(composer.cursor(), composer.text().len());
    assert_eq!(composer.apply(ComposerKey::Right), ComposerAction::None);
    assert_eq!(composer.apply(ComposerKey::Down), ComposerAction::None);
    composer.apply(ComposerKey::Clear);
    assert!(composer.is_empty());
}

#[test]
fn pasted_control_characters_are_dropped_and_crlf_becomes_newline() {
    let mut composer = Composer::new();
    composer.apply(ComposerKey::Paste("a\r\nb\x1b[31m\x07c\td".to_owned()));
    assert_eq!(composer.text(), "a\nb[31mc    d");
}

#[test]
fn layout_wraps_wide_characters_and_tracks_the_cursor() {
    let composer = typed("漢字漢字");
    let (rows, cursor) = composer.layout(8, 8);
    let texts: Vec<_> = rows.iter().map(|row| row.text().to_owned()).collect();
    assert_eq!(texts, ["› 漢字漢", "  字"]);
    assert_eq!(cursor, (1, 4));
}

#[test]
fn layout_scrolls_to_keep_the_cursor_visible() {
    let composer = typed("1\n2\n3\n4\n5");
    let (rows, cursor) = composer.layout(10, 2);
    let texts: Vec<_> = rows.iter().map(|row| row.text().to_owned()).collect();
    assert_eq!(texts, ["  4", "  5"]);
    assert_eq!(cursor, (1, 3));
}

#[test]
fn a_full_row_puts_the_cursor_on_a_fresh_row() {
    let composer = typed("abcd");
    let (rows, cursor) = composer.layout(6, 8);
    assert_eq!(rows.len(), 2);
    assert_eq!(cursor, (1, 2));
}

#[test]
fn the_terminal_cursor_follows_the_composer() {
    let vt = Vt::new(10, 20);
    let mut ui = terminal(&vt);
    ui.composer_mut().set_text("hello\nwor");
    ui.draw(None).unwrap();
    assert_eq!(&vt.screen()[..2], ["› hello", "  wor"]);
    assert_eq!(vt.cursor(), (1, 5));
    ui.composer_mut().apply(ComposerKey::Up);
    ui.draw(None).unwrap();
    assert_eq!(vt.cursor(), (0, 5));
}

#[test]
fn debug_does_not_show_the_input() {
    let composer = typed("my secret token");
    let debug = format!("{composer:?}");
    assert!(!debug.contains("secret"), "{debug}");
    assert!(debug.contains("Composer"));
    let mut composer = composer;
    let submitted = composer.apply(ComposerKey::Submit);
    assert!(!format!("{submitted:?}").contains("secret"));
}
