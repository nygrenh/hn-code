//! Recognizing credentials by name and shape.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

const NAME_PARTS: &[&str] = &[
    "TOKEN",
    "SECRET",
    "PASSWORD",
    "PASSWD",
    "PASSPHRASE",
    "CREDENTIAL",
    "COOKIE",
    "APIKEY",
    "API_KEY",
    "ACCESS_KEY",
    "PRIVATE_KEY",
    "AUTH",
    "NETRC",
];

/// How well-known credentials begin.
const PREFIXES: &[&str] = &[
    "ghp_",
    "gho_",
    "ghs_",
    "ghu_",
    "github_pat_",
    "glpat-",
    "sk-",
    "xoxb-",
    "xoxp-",
    "AKIA",
    "ASIA",
    "AIza",
    "hf_",
    "npm_",
    "eyJ",
];
/// Shorter words with such a prefix are ordinary text.
const MIN_SECRET: usize = 16;
const HIDDEN: &str = "[redacted]";

pub(super) fn is_secret_name(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    NAME_PARTS.iter().any(|part| name.contains(part))
}

/// Whether `text` holds a key block, a url with a password or a known kind of token.
pub(super) fn holds_secret(text: &str) -> bool {
    text.contains("-----BEGIN") || words(text).any(is_secret_word)
}

/// Replaces what looks like a credential and drops control characters.
pub(crate) fn redact(text: &str) -> String {
    if text.contains("-----BEGIN") {
        return HIDDEN.to_owned();
    }
    let mut after_name = false;
    let words = text.split_whitespace().map(|word| {
        let hidden = after_name || words(word).any(is_secret_word);
        // `password: x` and `password = x` name the next word, `password=x` this one.
        let bare = word.trim_end_matches([':', '=']);
        after_name = if bare.is_empty() {
            after_name || word == "="
        } else {
            is_secret_name(bare) && bare.len() < word.len()
        };
        let assigned = word
            .split_once(['=', ':'])
            .is_some_and(|(name, value)| !value.is_empty() && is_secret_name(name));
        if hidden || assigned {
            HIDDEN.to_owned()
        } else {
            word.chars().filter(|c| !c.is_control()).collect()
        }
    });
    words.collect::<Vec<_>>().join(" ")
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| c.is_whitespace() || "\"'`,;()<>[]{}=".contains(c))
}

fn is_secret_word(word: &str) -> bool {
    let known = word.len() >= MIN_SECRET && PREFIXES.iter().any(|prefix| word.starts_with(prefix));
    let login = word
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .is_some_and(|host| host.contains('@'));
    known || login
}
