//! Reads JSON text that was cut at a byte bound.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

/// The longest escape a cut can split: a surrogate pair without its last digit.
const MAX_SPLIT_ESCAPE: usize = 11;

/// The start of the string that opens the JSON object `text`, if its key is `name`.
///
/// `text` may be cut anywhere, also inside an escape. A whole string is returned whole.
pub fn string_start(text: &str, name: &str) -> Option<String> {
    let rest = text.trim_start().strip_prefix('{')?.trim_start();
    let rest = rest.strip_prefix('"')?.strip_prefix(name)?;
    let rest = rest.strip_prefix('"')?.trim_start().strip_prefix(':')?;
    let body = rest.trim_start().strip_prefix('"')?;
    let mut escaped = false;
    let end = body.char_indices().find_map(|(at, character)| {
        let closes = character == '"' && !escaped;
        escaped = character == '\\' && !escaped;
        closes.then_some(at)
    });
    let most = end.unwrap_or(body.len());
    let least = end.unwrap_or(most.saturating_sub(MAX_SPLIT_ESCAPE));
    (least..=most)
        .rev()
        .filter_map(|end| body.get(..end))
        .find_map(|body| ::serde_json::from_str(&format!("\"{body}\"")).ok())
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    use super::*;

    #[test]
    fn every_cut_of_a_text_gives_a_start_of_its_string() {
        let source = "a = \"é\\n\"\n\tb = '\u{1f600}'\u{1}";
        let raw = ::serde_json::json!({ "code": source }).to_string();
        let ascii = raw
            .replace('é', "\\u00e9")
            .replace('\u{1f600}', "\\ud83d\\ude00");
        for text in [raw, ascii] {
            let mut longest = 0;
            for end in text.find('=').expect("source")..=text.len() {
                let Some(cut) = text.get(..end) else { continue };
                let start = string_start(cut, "code").expect("a start");
                assert!(source.starts_with(&start), "{cut}: {start}");
                assert!(start.len() >= longest, "{cut}: {start}");
                longest = start.len();
            }
            assert_eq!(longest, source.len());
        }
    }

    #[test]
    fn other_text_has_no_start() {
        for text in [
            "",
            "{",
            "[1]",
            r#"{"cod"#,
            r#"{"code":1}"#,
            r#"{"other":"x"}"#,
        ] {
            assert_eq!(string_start(text, "code"), None, "{text}");
        }
        assert_eq!(string_start(r#"{"code":"\q"}"#, "code"), None);
    }
}
