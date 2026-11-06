use crate::prelude::*;

use std::time::Duration;

const VECTORS: [(i64, &str); 6] = [
    (0, "1970-01-01T00:00:00.000Z"),
    (951_868_799_999, "2000-02-29T23:59:59.999Z"),
    (1_709_164_800_000, "2024-02-29T00:00:00.000Z"),
    (1_793_968_496_789, "2026-11-06T12:34:56.789Z"),
    (253_402_300_799_999, "9999-12-31T23:59:59.999Z"),
    (86_399_999, "1970-01-01T23:59:59.999Z"),
];

#[test]
fn display_and_parse_match_known_vectors() {
    for (millis, text) in VECTORS {
        let timestamp = Timestamp::from_unix_millis(millis).unwrap();
        assert_eq!(timestamp.to_string(), text);
        assert_eq!(text.parse::<Timestamp>().unwrap(), timestamp, "{text}");
    }
}

#[test]
fn every_day_boundary_round_trips_through_text() {
    // Every 97th day across the range, plus the leap-day neighbourhood of 2100.
    let mut millis = 0_i64;
    while millis <= Timestamp::MAX.unix_millis() {
        let timestamp = Timestamp::from_unix_millis(millis).unwrap();
        assert_eq!(
            timestamp.to_string().parse::<Timestamp>().unwrap(),
            timestamp
        );
        millis += 97 * 86_400_000 + 12_345;
    }
    assert_eq!(
        "2100-03-01T00:00:00.000Z".parse::<Timestamp>().unwrap(),
        "2100-02-28T00:00:00.000Z"
            .parse::<Timestamp>()
            .unwrap()
            .checked_add(Duration::from_secs(86_400))
            .unwrap()
    );
}

#[test]
fn from_unix_millis_rejects_out_of_range() {
    for millis in [-1, i64::MIN, Timestamp::MAX.unix_millis() + 1, i64::MAX] {
        let error = Timestamp::from_unix_millis(millis).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::OutOfRange);
        assert_eq!(
            Timestamp::try_from(millis).unwrap_err().kind(),
            ErrorKind::OutOfRange
        );
    }
}

#[test]
fn parse_rejects_non_canonical_and_invalid_text() {
    for text in [
        "",
        "2026-11-06T12:34:56Z",
        "2026-11-06T12:34:56.78Z",
        "2026-11-06T12:34:56.7890Z",
        "2026-11-06T12:34:56.789+00:00",
        "2026-11-06T12:34:56.789z",
        "2026-11-06t12:34:56.789Z",
        "2026-11-06 12:34:56.789Z",
        "2026-13-06T12:34:56.789Z",
        "2026-00-06T12:34:56.789Z",
        "2026-11-31T12:34:56.789Z",
        "2026-11-00T12:34:56.789Z",
        "2025-02-29T00:00:00.000Z",
        "2100-02-29T00:00:00.000Z",
        "2026-11-06T24:00:00.000Z",
        "2026-11-06T23:60:00.000Z",
        "2026-11-06T23:59:60.000Z",
        "+026-11-06T12:34:56.789Z",
        "2026-11-06T12:34:56.-89Z",
        " 2026-11-06T12:34:56.789Z",
    ] {
        let error = text.parse::<Timestamp>().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidFormat, "{text:?}");
    }
}

#[test]
fn parse_rejects_dates_before_the_epoch() {
    let error = "1969-12-31T23:59:59.999Z".parse::<Timestamp>().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::OutOfRange);
    let error = "0000-01-01T00:00:00.000Z".parse::<Timestamp>().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::OutOfRange);
}

#[test]
fn arithmetic_stays_in_range() {
    let one_ms = Duration::from_millis(1);
    assert_eq!(Timestamp::MAX.checked_add(one_ms), None);
    assert_eq!(Timestamp::UNIX_EPOCH.checked_sub(one_ms), None);
    assert_eq!(Timestamp::UNIX_EPOCH.checked_add(Duration::MAX), None);
    let later = Timestamp::UNIX_EPOCH
        .checked_add(Duration::from_secs(2))
        .unwrap();
    assert_eq!(later.unix_millis(), 2_000);
    assert_eq!(
        later.checked_sub(Duration::from_secs(2)),
        Some(Timestamp::UNIX_EPOCH)
    );
    assert_eq!(
        later.saturating_duration_since(Timestamp::UNIX_EPOCH),
        Duration::from_secs(2)
    );
    assert_eq!(
        Timestamp::UNIX_EPOCH.saturating_duration_since(later),
        Duration::ZERO
    );
}

#[test]
fn now_is_within_range_and_millisecond_precise() {
    let now = Timestamp::now().unwrap();
    assert!(now > Timestamp::UNIX_EPOCH);
    assert!(now <= Timestamp::MAX);
    assert_eq!(i64::from(now), now.unix_millis());
}

#[test]
fn debug_shows_canonical_text() {
    assert_eq!(
        format!("{:?}", Timestamp::UNIX_EPOCH),
        "Timestamp(1970-01-01T00:00:00.000Z)"
    );
}

#[test]
fn public_types_are_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Timestamp>();
    assert_send_sync::<Error>();
}
