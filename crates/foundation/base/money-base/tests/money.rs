use hn_code_money_base::{ErrorKind, MAX_DECIMAL_BYTES, PicoUsd, Price};
use proptest::prelude::*;

fn pico(value: u64) -> PicoUsd {
    PicoUsd::from_pico(value)
}

#[test]
fn price_parses_provider_forms() {
    for (text, price) in [
        ("0", Price::Free),
        ("0.0", Price::Free),
        ("-1", Price::Dynamic),
        ("-1.000", Price::Dynamic),
        ("-1e0", Price::Dynamic),
        ("0.000000000001", Price::Fixed(pico(1))),
        ("0.0000000000004", Price::Free),
        ("0.0000000000005", Price::Fixed(pico(1))),
        ("1e-6", Price::Fixed(pico(1_000_000))),
        ("2.5E-7", Price::Fixed(pico(250_000))),
        ("1e+2", Price::Fixed(pico(100_000_000_000_000))),
        (".5", Price::Fixed(pico(500_000_000_000))),
        ("3.", Price::Fixed(pico(3_000_000_000_000))),
        ("0.0000025", Price::Fixed(pico(2_500_000))),
        ("18446744.073709551615", Price::Fixed(PicoUsd::MAX)),
        ("1e-99999999999", Price::Free),
    ] {
        assert_eq!(Price::parse(text).unwrap(), price, "{text}");
        assert_eq!(text.parse::<Price>().unwrap(), price, "{text}");
    }
}

#[test]
fn price_rejects_invalid_text() {
    let long = "1".repeat(MAX_DECIMAL_BYTES + 1);
    for (text, kind) in [
        ("", ErrorKind::InvalidFormat),
        ("abc", ErrorKind::InvalidFormat),
        ("NaN", ErrorKind::InvalidFormat),
        ("inf", ErrorKind::InvalidFormat),
        ("-", ErrorKind::InvalidFormat),
        (".", ErrorKind::InvalidFormat),
        ("+1", ErrorKind::InvalidFormat),
        (" 1", ErrorKind::InvalidFormat),
        ("1 ", ErrorKind::InvalidFormat),
        ("1e", ErrorKind::InvalidFormat),
        ("1e+", ErrorKind::InvalidFormat),
        ("e5", ErrorKind::InvalidFormat),
        ("1.2.3", ErrorKind::InvalidFormat),
        ("--1", ErrorKind::InvalidFormat),
        ("1,5", ErrorKind::InvalidFormat),
        ("-0.5", ErrorKind::Negative),
        ("-1.5", ErrorKind::Negative),
        ("18446744.073709551616", ErrorKind::OutOfRange),
        ("1e20", ErrorKind::OutOfRange),
        ("99999999999999999999999", ErrorKind::OutOfRange),
        ("1e99999999999", ErrorKind::OutOfRange),
        (long.as_str(), ErrorKind::TooLong),
    ] {
        assert_eq!(Price::parse(text).unwrap_err().kind(), kind, "{text}");
    }
    let max_len = format!("0.{}", "0".repeat(MAX_DECIMAL_BYTES - 3));
    assert_eq!(Price::parse(&max_len).unwrap(), Price::Free);
}

#[test]
fn pico_usd_parse_rejects_dynamic_marker() {
    assert_eq!(
        PicoUsd::parse_decimal("-1").unwrap_err().kind(),
        ErrorKind::Negative
    );
    assert_eq!(PicoUsd::parse_decimal("0").unwrap(), PicoUsd::ZERO);
    assert_eq!("0.25".parse::<PicoUsd>().unwrap(), pico(250_000_000_000));
}

#[test]
fn display_is_trimmed_decimal_usd() {
    for (value, text) in [
        (0, "0"),
        (1, "0.000000000001"),
        (1_000_000, "0.000001"),
        (1_500_000_000_000, "1.5"),
        (12_000_000_000_000, "12"),
        (u64::MAX, "18446744.073709551615"),
    ] {
        assert_eq!(pico(value).to_string(), text);
    }
    assert_eq!(Price::Free.to_string(), "0");
    assert_eq!(Price::Dynamic.to_string(), "-1");
    assert_eq!(Price::Fixed(pico(250_000)).to_string(), "0.00000025");
}

#[test]
fn arithmetic_is_checked_or_saturating() {
    assert_eq!(pico(1).checked_add(pico(2)), Some(pico(3)));
    assert_eq!(PicoUsd::MAX.checked_add(pico(1)), None);
    assert_eq!(PicoUsd::MAX.saturating_add(pico(1)), PicoUsd::MAX);
    assert_eq!(pico(3).checked_mul(4), Some(pico(12)));
    assert_eq!(PicoUsd::MAX.checked_mul(2), None);
}

#[test]
fn conversions_and_amounts() {
    assert_eq!(PicoUsd::from(7_u64).as_pico(), 7);
    assert_eq!(u64::from(pico(7)), 7);
    assert_eq!(Price::from(PicoUsd::ZERO), Price::Free);
    assert_eq!(Price::from_amount(pico(5)), Price::Fixed(pico(5)));
    assert_eq!(Price::Free.amount(), Some(PicoUsd::ZERO));
    assert_eq!(Price::Fixed(pico(5)).amount(), Some(pico(5)));
    assert_eq!(Price::Dynamic.amount(), None);
}

#[test]
fn debug_is_non_empty() {
    assert_eq!(format!("{:?}", pico(1_500_000_000_000)), "PicoUsd(1.5 USD)");
    assert_eq!(format!("{:?}", Price::Dynamic), "Dynamic");
    let error = Price::parse("x").unwrap_err();
    assert!(!format!("{error:?}").is_empty());
    assert_eq!(error.to_string(), "invalid decimal text");
}

#[test]
fn public_types_are_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<PicoUsd>();
    assert_send_sync::<Price>();
    assert_send_sync::<hn_code_money_base::Error>();
}

proptest! {
    #[test]
    fn pico_usd_display_parse_round_trips(value in any::<u64>()) {
        let amount = pico(value);
        prop_assert_eq!(amount.to_string().parse::<PicoUsd>().unwrap(), amount);
    }

    #[test]
    fn price_display_parse_round_trips(value in any::<u64>()) {
        let price = Price::from_amount(pico(value));
        prop_assert_eq!(price.to_string().parse::<Price>().unwrap(), price);
    }

    #[test]
    fn exponent_form_matches_plain_form(value in any::<u64>(), shift in 0_u32..8) {
        // value × 10^-12 written as `value e-12` and as `(value × 10^shift) e-(12+shift)`.
        let plain = format!("{value}e-12");
        let shifted = format!("{value}{}e-{}", "0".repeat(shift as usize), 12 + shift);
        prop_assert_eq!(PicoUsd::parse_decimal(&plain).unwrap(), pico(value));
        prop_assert_eq!(PicoUsd::parse_decimal(&shifted).unwrap(), pico(value));
    }

    #[test]
    fn accepted_text_reparses_to_same_value(text in "-?[0-9]{0,22}(\\.[0-9]{0,22})?([eE][+-]?[0-9]{1,3})?|\\PC{0,70}") {
        if let Ok(price) = Price::parse(&text) {
            prop_assert_eq!(price.to_string().parse::<Price>().unwrap(), price);
        }
        if let Ok(amount) = PicoUsd::parse_decimal(&text) {
            prop_assert_eq!(amount.to_string().parse::<PicoUsd>().unwrap(), amount);
        }
    }

    #[test]
    fn sub_pico_digit_rounds_half_up(value in 0_u64..1_000_000_000, digit in 0_u8..10) {
        let text = format!("{value}{digit}e-13");
        let expected = value + u64::from(digit >= 5);
        prop_assert_eq!(PicoUsd::parse_decimal(&text).unwrap(), pico(expected));
    }
}
