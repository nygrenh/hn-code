//! Rows of a file: nothing is lost, and nothing hidden stays hidden.
use crate::prelude::*;

use crate::files::{FileText, NARROWEST};

use super::contents;

fn rows(data: &[u8], columns: usize) -> Vec<(String, String)> {
    let text = FileText::new(contents(data, u64::MAX), columns);
    assert!(!text.is_binary());
    (0..text.len()).map(|at| text.row(at).unwrap()).collect()
}

#[test]
fn a_long_line_goes_on_in_the_next_rows_without_a_number() {
    let line = "abcdefghij".repeat(4);
    let found = rows(format!("{line}\r\nend").as_bytes(), 0);
    let shown: String = found[..3].iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(shown, line);
    assert!(found.iter().all(|(_, text)| text.len() <= NARROWEST));
    let numbers: Vec<_> = found.iter().map(|(number, _)| number.trim()).collect();
    assert_eq!(numbers, ["1", "", "", "2"]);
    assert_eq!(found[3].1, "end");
}

#[test]
fn tabs_wide_and_hidden_characters_take_the_room_they_are_drawn_in() {
    let found = rows("a\tb\u{1b}[0m\u{202e}\n".as_bytes(), 80);
    assert_eq!(found[0].1, "a   b\\u{1b}[0m\\u{202e}");
    assert_eq!(rows("漢".repeat(9).as_bytes(), 0).len(), 2);
}

#[test]
fn a_file_without_text_has_no_rows() {
    let of = |data: &[u8]| FileText::new(contents(data, u64::MAX), 80);
    assert!(of(b"\x89PNG\xff").is_binary());
    assert!(of(b"a\0b").is_binary());
    let empty = of(b"");
    assert!(!empty.is_binary());
    assert_eq!(empty.len(), 0);
}
