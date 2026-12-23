//! Every adversarial text stays within limits that do not grow with its size.
use crate::prelude::*;
use crate::{
    CHECK_INTERVAL,
    budget::{Limits, spread},
    describe::text_within,
    tests::{small, text},
};

/// Rows of `row` up to about `bytes`.
fn fill(bytes: usize, row: impl Fn(usize) -> String) -> String {
    let mut out = String::new();
    let mut at = 0;
    while out.len() < bytes {
        out.push_str(&row(at));
        at += 1;
    }
    out
}

/// Letters that look random but repeat between runs.
fn scatter(at: usize, len: usize, letters: &[u8]) -> String {
    let mut state = at as u64 + 1;
    (0..len)
        .map(|_| {
            state = state
                .wrapping_mul(0x5851_f42d_4c95_7f2d)
                .wrapping_add(0x1405_7b7e_f767_814f);
            char::from(letters[(state >> 33) as usize % letters.len()])
        })
        .collect()
}

fn adversarial(bytes: usize) -> Vec<(&'static str, String)> {
    let record = |at: usize| format!("{{\"id\": {at}, \"tag\": \"t{}\"}}", at % 7);
    vec![
        ("one line", "x".repeat(bytes)),
        ("one line of words", "ab ".repeat(bytes / 3)),
        ("blank lines", "\n".repeat(bytes)),
        ("tiny lines", "1\n".repeat(bytes / 2)),
        (
            "distinct lines",
            fill(bytes, |at| scatter(at, 40, b"ab ,=;|(){}") + "\n"),
        ),
        (
            "near copies",
            fill(bytes, |at| {
                format!("a{}b {}\n", "=".repeat(at % 17), ";".repeat(at % 13))
            }),
        ),
        (
            "many columns",
            fill(bytes, |at| scatter(at, 200, b"a ") + "\n"),
        ),
        ("open lists", "[".repeat(bytes)),
        ("nested dicts", "{\"a\":".repeat(bytes / 5)),
        ("empty dicts", format!("[{}", "{},".repeat(bytes / 3))),
        (
            "records",
            format!("[{}1]", fill(bytes, |at| record(at) + ", ")),
        ),
        (
            "near JSON",
            format!("[{}", fill(bytes, |at| record(at) + ",\n")),
        ),
        (
            "near JSON lines",
            fill(bytes, |at| record(at).replace('}', "\n")),
        ),
        (
            "many keys",
            format!(
                "{{{}\"z\":1}}",
                fill(bytes, |at| format!("\"k{at}\":{{\"n\":1}},"))
            ),
        ),
        (
            "different records",
            fill(bytes, |at| {
                format!(
                    "{{\"{}\":{{\"{}\":1}}}}\n",
                    scatter(at, 9, b"abcdef"),
                    scatter(at, 7, b"xyz")
                )
            }),
        ),
        (
            "ragged table",
            format!(
                "a,b\n{}{}",
                "1,2\n".repeat(30),
                fill(bytes, |at| "7,".repeat(at % 40) + "7\n")
            ),
        ),
        (
            "open quotes",
            format!(
                "a,b\n{}{}",
                "1,2\n".repeat(30),
                fill(bytes, |_| "\"1,2\n".to_owned())
            ),
        ),
        ("escapes", format!("[\"{}\"]", "\\n".repeat(bytes / 2))),
    ]
}

/// Bytes, rows, values and memory of one run against `limits`.
fn check(name: &str, input: &str, limits: Limits) {
    let mut calls = 0;
    let shape = text_within(input, Mode::Full, limits, &mut || {
        calls += 1;
        false
    })
    .unwrap();
    let work = shape.work();
    let detail = limits.text_units + 2 * limits.json_bytes + limits.found_bytes;
    // One line may pass a limit before it is noticed.
    assert!(work.bytes_read <= detail * 3 / 2, "{name}: {work:?}");
    let scanned = 2 * input.len() as u64 + limits.search_units;
    assert!(work.bytes_scanned <= scanned, "{name}: {work:?}");
    assert!(
        work.rows_read <= limits.text_units / 8 + limits.found_rows,
        "{name}: {work:?}"
    );
    assert!(work.values_visited <= 3 * detail, "{name}: {work:?}");
    assert!(work.entries_held <= 30_000, "{name}: {work:?}");
    assert_eq!(calls, work.cancel_checks, "{name}");
    assert!(
        calls <= 2 + (3 * scanned + 8 * detail) / CHECK_INTERVAL,
        "{name}: {work:?}"
    );
    assert!(shape.as_str().len() <= Mode::Full.max_bytes(), "{name}");
}

#[test]
fn adversarial_texts_stay_within_the_limits() {
    for (name, input) in adversarial(1 << 20) {
        check(name, &input, small());
    }
}

#[test]
fn detailed_work_does_not_grow_with_the_input() {
    let sizes = [1 << 18, 1 << 21];
    let [short, long] = sizes.map(adversarial);
    for ((name, short), (_, long)) in short.iter().zip(&long) {
        let (short, long) = (text(short, small()).work(), text(long, small()).work());
        let total = |work: crate::Work| work.bytes_read + work.rows_read + work.values_visited;
        // The small one already uses the whole budget, so eight times the size changes little.
        assert!(
            total(long) <= total(short) * 3 + 10_000,
            "{name}: {short:?} {long:?}"
        );
    }
}

#[test]
fn real_limits_hold_for_inputs_beyond_them() {
    for (name, input) in adversarial(14 << 20)
        .into_iter()
        .filter(|(name, _)| ["distinct lines", "records"].contains(name))
    {
        check(name, &input, Limits::default());
    }
}

#[test]
fn cancelling_stops_within_one_interval() {
    for (name, input) in adversarial(1 << 20) {
        let calls = text(&input, Limits::default()).work().cancel_checks;
        for stop in [1, calls / 2, calls].into_iter().filter(|stop| *stop > 0) {
            let mut asked = 0;
            let result = text_within(&input, Mode::Full, Limits::default(), &mut || {
                asked += 1;
                asked == stop
            });
            assert!(
                matches!(result.unwrap_err().kind(), ErrorKind::Cancelled),
                "{name}"
            );
            assert_eq!(asked, stop, "{name}: asked again after stopping");
        }
    }
}

#[test]
fn blocks_start_and_end_with_the_edges_and_cover_all() {
    assert_eq!(spread(1, 64), [0]);
    assert_eq!(spread(2, 64), [0, 1]);
    assert_eq!(spread(1000, 8), [0, 7, 4, 2, 6, 1, 5, 3]);
    let mut all = spread(1000, 60);
    all.sort_unstable();
    assert_eq!(all, (0..60).collect::<Vec<_>>());
}

#[test]
fn start_end_and_middle_are_read() {
    let mut input = fill(1 << 20, |at| format!("row {at} fine\n"));
    input.insert_str(0, "first <<\n");
    input.push_str("last (>>)\n");
    let shape = text(&input, small());
    assert!(shape.as_str().contains("line 1: first <<"), "{shape}");
    assert!(shape.as_str().contains(": last (>>)"), "{shape}");
    assert!(shape.is_sampled());
}

#[test]
fn unusual_rows_are_not_searched_in_text_without_a_usual_form() {
    let input = fill(1 << 20, |at| scatter(at, 60, b"ab ,=;|(){}") + "\n");
    let shape = text(&input, small());
    assert!(
        shape.as_str().contains("rare values may be missing"),
        "{shape}"
    );
}
