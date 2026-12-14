use crate::prelude::*;

use super::*;

#[test]
fn short_code_is_shown_whole() {
    assert_eq!(visible("a\r\nb", 10), ("a\nb".into(), 0));
    assert_eq!(visible("", 10), (String::new(), 0));
}

#[test]
fn extra_lines_are_counted() {
    assert_eq!(visible("1\n2\n3\n4", 2), ("1\n2".into(), 2));
}

#[test]
fn long_lines_are_cut_at_a_character() {
    let (shown, hidden) = visible(&"é".repeat(MAX_COLUMNS + 5), 10);
    assert_eq!(shown.chars().count(), MAX_COLUMNS + 1);
    assert!(shown.ends_with('…'));
    assert_eq!(hidden, 0);
}
