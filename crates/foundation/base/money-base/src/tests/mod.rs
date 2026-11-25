use crate::prelude::*;

use crate::decimal::parse;

#[test]
fn exact_flag_tracks_dropped_nonzero_digits() {
    for (text, pico, exact) in [
        ("1", 1_000_000_000_000, true),
        ("1.0000000000000000", 1_000_000_000_000, true),
        ("0.0000000000005", 1, false),
        ("0.0000000000004", 0, false),
        ("1e-13", 0, false),
        ("5e-13", 1, false),
        ("0", 0, true),
        ("0e-99", 0, true),
    ] {
        let parsed = parse(text).unwrap();
        assert_eq!((parsed.pico, parsed.exact), (pico, exact), "{text}");
    }
}

#[test]
fn near_dynamic_negatives_are_not_dynamic() {
    for text in ["-0.9999999999999", "-1.0000000000001", "-0", "-2"] {
        assert_eq!(
            Price::parse(text).unwrap_err().kind(),
            ErrorKind::Negative,
            "{text}"
        );
    }
}
