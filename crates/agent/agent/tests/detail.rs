//! `ProviderDetail`: sanitising, bounding and recovery from a source chain.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions and fixtures"
)]
use hn_code_agent::{MAX_PROVIDER_DETAIL_BYTES, ProviderDetail};
use proptest::prelude::*;
use std::{error::Error as StdError, fmt};

#[derive(Debug)]
struct Wrapper(ProviderDetail);

impl fmt::Display for Wrapper {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("wrapper")
    }
}

impl StdError for Wrapper {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&self.0)
    }
}

#[test]
fn control_and_invisible_characters_collapse_to_single_spaces() {
    let detail =
        ProviderDetail::sanitised("  bad\r\n\trequest\u{1b}[0m \u{202E}x\u{200B}y\u{FEFF} ")
            .unwrap();
    assert_eq!(detail.as_str(), "bad request [0m x y");
}

#[test]
fn empty_or_blank_text_is_no_detail() {
    for text in ["", "   ", "\n\t\u{0}\u{7f}", "\u{200B}"] {
        assert!(ProviderDetail::sanitised(text).is_none(), "{text:?}");
    }
}

#[test]
fn key_like_words_are_redacted() {
    let detail = ProviderDetail::sanitised(
        "Incorrect key 'sk-or-v1-0123456789abcdef' given; risk-free sk-1",
    )
    .unwrap();
    assert_eq!(
        detail.as_str(),
        "Incorrect key 'sk-[redacted] given; risk-free sk-1"
    );
}

#[test]
fn long_text_is_cut_at_a_character_boundary_with_a_mark() {
    let detail = ProviderDetail::sanitised(&"é".repeat(MAX_PROVIDER_DETAIL_BYTES)).unwrap();
    assert!(detail.as_str().len() <= MAX_PROVIDER_DETAIL_BYTES);
    assert!(detail.as_str().ends_with('…'));
    let exact = "x".repeat(MAX_PROVIDER_DETAIL_BYTES);
    assert_eq!(ProviderDetail::sanitised(&exact).unwrap().as_str(), exact);
}

#[test]
fn find_walks_the_source_chain_and_debug_hides_the_text() {
    let detail = ProviderDetail::sanitised("upstream said no").unwrap();
    let wrapper = Wrapper(detail.clone());
    assert_eq!(ProviderDetail::find(&wrapper), Some(&detail));
    assert_eq!(ProviderDetail::find(&detail), Some(&detail));
    assert!(ProviderDetail::find(&std::io::Error::other("plain")).is_none());
    let debug = format!("{wrapper:?}");
    assert!(!debug.contains("upstream said no"), "{debug}");
    assert_eq!(detail.to_string(), "upstream said no");
}

proptest! {
    #[test]
    fn sanitised_text_is_bounded_and_printable(text in any::<String>()) {
        if let Some(detail) = ProviderDetail::sanitised(&text) {
            let out = detail.as_str();
            prop_assert!(out.len() <= MAX_PROVIDER_DETAIL_BYTES);
            prop_assert!(!out.chars().any(char::is_control));
            prop_assert!(!out.starts_with(' ') && !out.contains("  "));
        }
    }
}
