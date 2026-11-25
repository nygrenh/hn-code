#![no_main]

use libfuzzer_sys::fuzz_target;
use money_base::{PicoUsd, Price};

// Parses provider decimal text as amount and price; accepted values must
// round-trip through Display. Must never panic.
fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Ok(amount) = text.parse::<PicoUsd>() {
        assert_eq!(amount.to_string().parse::<PicoUsd>().ok(), Some(amount));
    }
    if let Ok(price) = text.parse::<Price>() {
        assert_eq!(price.to_string().parse::<Price>().ok(), Some(price));
    }
});
