//! One odd record late in the data, below and beyond the limits for reading everything.

use hn_code_data_shape::{Description, Mode, describe_text};
use std::fmt::Write;

fn describe(text: &str, mode: Mode) -> Description {
    describe_text(text, mode, &mut || false).unwrap()
}

/// `rows` lines with `odd` in place of the one at 7/10.
fn with_odd(rows: usize, row: impl Fn(usize) -> String, odd: &str) -> String {
    let mut out = String::new();
    for at in 0..rows {
        let row = if at == rows * 7 / 10 {
            odd.to_owned()
        } else {
            row(at)
        };
        writeln!(out, "{row}").unwrap();
    }
    out
}

#[test]
fn a_late_unit_change_shows_at_every_size() {
    for rows in [10, 1_000, 50_000, 300_000] {
        let text = with_odd(
            rows,
            |at| format!("10:{:02} job {at} took {}ms", at % 60, at % 911),
            "10:01 job 5 took 1.5s",
        );
        for mode in [Mode::Full, Mode::Structure] {
            let shape = describe(&text, mode);
            let odd = if shape.is_sampled() {
                "1+x #.#s"
            } else {
                "1x #.#s"
            };
            assert!(shape.as_str().contains(odd), "{rows} rows: {shape}");
            assert_eq!(shape.is_sampled(), rows == 300_000, "{rows} rows");
        }
    }
}

#[test]
fn a_late_odd_record_shows_at_every_size() {
    for rows in [10, 1_000, 300_000] {
        let row = |at| format!(r#"{{"id": {at}, "minutes": {}}}"#, at % 300);
        let text = with_odd(rows, row, r#"{"id": 7, "minutes": "95"}"#);
        let shape = describe(&text, Mode::Full);
        let odd = if rows == 300_000 {
            r#"1+x str "95""#
        } else {
            r#"1x str "95""#
        };
        assert!(shape.as_str().contains(odd), "{rows} rows: {shape}");
        let missing = describe(&with_odd(rows, row, r#"{"id": 7}"#), Mode::Structure);
        assert!(
            missing.as_str().contains("MISSING"),
            "{rows} rows: {missing}"
        );
    }
}

#[test]
fn a_late_odd_record_shows_in_one_large_document() {
    let mut text = String::from("[");
    for at in 0..500_000 {
        let minutes = if at == 390_000 {
            "null".to_owned()
        } else {
            (at % 300).to_string()
        };
        write!(text, "{{\"id\": {at}, \"minutes\": {minutes}}}, ").unwrap();
    }
    text.push_str("{\"id\": 1, \"minutes\": 2}]");
    let shape = describe(&text, Mode::Full);
    assert!(shape.is_sampled());
    assert!(shape.as_str().contains("| 1+x None"), "{shape}");
}

#[test]
fn sampled_descriptions_say_so_and_show_no_exact_counts() {
    let row = |at: usize| {
        format!(
            "10:{:02} job {at} state {}",
            at % 60,
            ["up", "down"][at % 2]
        )
    };
    let small = describe(&with_odd(100, row, "stop"), Mode::Full);
    assert!(!small.is_sampled());
    assert!(!small.as_str().contains("sampled"), "{small}");
    assert!(small.as_str().contains("99x"), "{small}");
    assert!(!small.as_str().contains("+x"), "{small}");

    let text = with_odd(400_000, row, "stop");
    let large = describe(&text, Mode::Full);
    assert!(large.is_sampled());
    let mut lines = large.as_str().lines();
    // Totals that are cheap to count stay exact.
    let first = format!(
        "text, 400000 lines, {} bytes; # is a number, * is text",
        text.len()
    );
    assert_eq!(lines.next(), Some(first.as_str()));
    let note = lines.next().unwrap();
    assert!(
        note.starts_with("sampled: ") && note.contains(" MB ("),
        "{note}"
    );
    for line in lines.filter(|line| line.contains("x ")) {
        assert!(line.contains("+x "), "looks exact: {line}");
    }
    assert!(large.as_str().contains("line 280001: stop"), "{large}");
}
