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

#[test]
fn chunks_hold_every_line_once() {
    let lines = |n: usize| vec!["x"; n].join("\n");
    assert_eq!(chunks(""), [""]);
    assert_eq!(chunks(&lines(CODE_CHUNK_LINES)), [lines(CODE_CHUNK_LINES)]);
    assert_eq!(
        chunks(&format!("{}\n", lines(CODE_CHUNK_LINES))),
        [lines(CODE_CHUNK_LINES), String::new()]
    );
    let long = lines(CODE_CHUNK_LINES * 2 + 1);
    assert_eq!(chunks(&long).len(), 3);
    assert_eq!(chunks(&long).join("\n"), long);
}

#[test]
fn every_line_break_becomes_a_newline() {
    assert_eq!(unify_breaks("a\rb\r\nc\n\rd\n\ne\r"), "a\nb\nc\nd\n\ne\n");
}

#[test]
fn right_to_left_text_stays_whole() {
    let code = format!("{}שלום", "1\n".repeat(CODE_CHUNK_LINES * 2));
    assert_eq!(chunks(&code), [code.as_str()]);
}
