//! The `run_script` argument envelope: one JSON object holding the source, its
//! short description and its options.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::time::Duration;

use agent::{
    MAX_SCRIPT_OUTPUT_BYTES, MAX_SCRIPT_SOURCE_BYTES, MAX_SCRIPT_TIMEOUT, ScriptOptions,
    ScriptSource, ToolArgs,
};

const HEADER: &str = "# options:";
const SHAPE: &str =
    r#"send one object: {"code": "<Python source>", "short_description": "<action phrase>"}"#;
/// Most bytes of the model's short description of the script.
const MAX_DESCRIPTION_BYTES: usize = 200;
// Parser text quotes model input; this bounds the quote.
const MAX_DETAIL_BYTES: usize = 200;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    code: String,
    #[serde(default)]
    short_description: Option<String>,
}

/// A validated script call: its source, short description and options.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ScriptCall {
    pub source: ScriptSource,
    pub short_description: Option<String>,
    pub options: ScriptOptions,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    #[serde(default, deserialize_with = "present")]
    timeout_ms: Option<u64>,
    #[serde(default, deserialize_with = "present")]
    max_output_bytes: Option<u32>,
}

// A present key needs a value: null is not "absent".
fn present<'de, T: serde::Deserialize<'de>, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

/// Validates the exact argument text. The error text teaches the model what to fix.
pub(super) fn parse(args: &ToolArgs) -> Result<ScriptCall, String> {
    let envelope = envelope(args.as_str())?;
    let code = envelope.code;
    if code.len() > MAX_SCRIPT_SOURCE_BYTES {
        return Err(format!(
            "the script is {} bytes; the limit is {MAX_SCRIPT_SOURCE_BYTES} bytes. \
             Write a large file in parts, one script per part",
            code.len()
        ));
    }
    if let Some(index) = code.lines().position(|line| line.contains('\0')) {
        return Err(format!("line {}: remove the NUL character", index + 1));
    }
    let short_description = short_description(envelope.short_description)?;
    let options = options(&code)?;
    check_body(&code)?;
    let source = ScriptSource::try_new(code).map_err(|error| error.message().to_owned())?;
    Ok(ScriptCall {
        source,
        short_description,
        options,
    })
}

/// Whether a source that did nothing looks like source text encoded twice.
pub(super) fn looks_double_encoded(source: &ScriptSource) -> bool {
    matches!(
        serde_json::from_str(source.as_str()),
        Ok(serde_json::Value::String(_) | serde_json::Value::Object(_))
    )
}

fn envelope(json: &str) -> Result<Envelope, String> {
    if !json.trim_start().starts_with('{') {
        let twice = matches!(
            serde_json::from_str(json),
            Ok(serde_json::Value::String(inner)) if inner.trim_start().starts_with('{')
        );
        return Err(if twice {
            format!("run_script arguments were JSON-encoded twice; {SHAPE}, not a string")
        } else {
            format!("run_script arguments are not a JSON object; {SHAPE}")
        });
    }
    serde_json::from_str::<Envelope>(json).map_err(|error| {
        let detail = detail(&error);
        if error.is_data() {
            format!("run_script arguments are invalid: {detail}; {SHAPE}")
        } else {
            format!("run_script arguments are not valid JSON: {detail}; {SHAPE}")
        }
    })
}

/// The short description of a script, kept on one line and within the byte bound.
fn short_description(description: Option<String>) -> Result<Option<String>, String> {
    let Some(description) = description else {
        return Ok(None);
    };
    let description = description.replace(['\n', '\r'], " ").trim().to_owned();
    if description.len() > MAX_DESCRIPTION_BYTES {
        return Err(format!(
            "the short_description is {} bytes; the limit is {MAX_DESCRIPTION_BYTES} bytes; \
             shorten it to one line",
            description.len()
        ));
    }
    Ok((!description.is_empty()).then_some(description))
}

fn options(code: &str) -> Result<ScriptOptions, String> {
    let is_header = |line: &str| {
        line.trim_start()
            .strip_prefix(HEADER)
            .is_some_and(|rest| rest.trim_start().starts_with('{'))
    };
    let first = code.lines().next().unwrap_or_default();
    let has_header = first.starts_with(HEADER);
    if let Some(index) = code.lines().skip(1).position(is_header) {
        let line = index + 2;
        return Err(if has_header {
            format!("line {line}: duplicate options header; keep only the one on line 1")
        } else {
            format!("line {line}: the options header must be the first line")
        });
    }
    if !has_header {
        return if is_header(first) {
            Err("line 1: remove the spaces before the options header".to_owned())
        } else {
            Ok(ScriptOptions::default())
        };
    }
    let max_ms = MAX_SCRIPT_TIMEOUT.as_millis();
    let usage = format!(
        "use # options: {{\"timeout_ms\": n, \"max_output_bytes\": n}} with integers from 1 to \
         {max_ms} and from 1 to {MAX_SCRIPT_OUTPUT_BYTES}"
    );
    let text = first.strip_prefix(HEADER).unwrap_or_default().trim();
    if !text.starts_with('{') {
        return Err(format!(
            "line 1: the options header is not a JSON object; {usage}"
        ));
    }
    let header: Header = serde_json::from_str(text).map_err(|error| {
        format!(
            "line 1: invalid options header: {}; {usage}",
            detail(&error)
        )
    })?;
    ScriptOptions::try_new(
        header.timeout_ms.map(Duration::from_millis),
        header.max_output_bytes,
    )
    .map_err(|_out_of_range| format!("line 1: an option is out of range; {usage}"))
}

fn check_body(code: &str) -> Result<(), String> {
    let mut lines = code
        .lines()
        .enumerate()
        .filter(|(index, line)| {
            !line.trim().is_empty() && !(*index == 0 && line.starts_with(HEADER))
        })
        .peekable();
    let Some((index, first)) = lines.peek().copied() else {
        return Err("the script is empty; put Python source in code".to_owned());
    };
    if first.trim_start().starts_with("```") {
        return Err(format!(
            "line {}: remove the Markdown fences; code is plain Python source",
            index + 1
        ));
    }
    let mut statements = lines.filter(|(_, line)| !line.trim_start().starts_with('#'));
    let Some((index, first)) = statements.next() else {
        return Ok(());
    };
    let indented = |line: &str| line.starts_with([' ', '\t']);
    if indented(first) && statements.all(|(_, line)| indented(line)) {
        return Err(format!(
            "line {}: the whole script is indented; start top-level statements in column 1",
            index + 1
        ));
    }
    Ok(())
}

fn detail(error: &serde_json::Error) -> String {
    let mut text = error.to_string();
    text.truncate(text.floor_char_boundary(MAX_DETAIL_BYTES));
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(code: &str) -> String {
        let args = serde_json::json!({ "code": code }).to_string();
        parse(&ToolArgs::try_new(args).expect("args fit")).expect_err(code)
    }

    #[test]
    fn source_errors_name_the_line_and_the_fix() {
        for (code, want) in [
            ("", "the script is empty"),
            ("# options: {}\n \n", "the script is empty"),
            ("\n```python\nx\n```", "line 2: remove the Markdown fences"),
            ("\n  a = 1\n  b = 2", "line 2: the whole script is indented"),
            ("x = 1\ny = '\0'", "line 2: remove the NUL"),
            (
                "x = 1\n# options: {}",
                "line 2: the options header must be the first line",
            ),
            (
                "# options: {}\n# options: {}\nx",
                "line 2: duplicate options header",
            ),
            (" # options: {}\nx", "line 1: remove the spaces"),
            (
                "# options: fast\nx",
                "line 1: the options header is not a JSON object",
            ),
            ("# options: {\"timeout\": 1}\nx", "unknown field `timeout`"),
            (
                "# options: {\"timeout_ms\": true}\nx",
                "line 1: invalid options header",
            ),
            (
                "# options: {\"timeout_ms\": 1.5}\nx",
                "line 1: invalid options header",
            ),
            (
                "# options: {\"timeout_ms\": -1}\nx",
                "line 1: invalid options header",
            ),
            (
                "# options: {\"timeout_ms\": 0}\nx",
                "line 1: an option is out of range",
            ),
            ("# options: {\"timeout_ms\": 999999999}\nx", "out of range"),
            (
                "# options: {\"max_output_bytes\": 99999999999}\nx",
                "line 1: invalid options",
            ),
        ] {
            let text = refusal(code);
            assert!(text.contains(want), "{code:?}: {text}");
        }
    }

    #[test]
    fn envelope_errors_say_what_is_wrong() {
        for (json, want) in [
            ("", "not a JSON object"),
            ("[\"print(1)\"]", "not a JSON object"),
            (r#""{\"code\":\"x\"}""#, "encoded twice"),
            ("{\"code\":\"x", "not valid JSON"),
            ("{}", "missing field `code`"),
            ("{\"code\":1}", "invalid type"),
            ("{\"code\":\"x\",\"cwd\":\"/\"}", "unknown field `cwd`"),
            ("{\"code\":\"x\",\"code\":\"y\"}", "duplicate field"),
        ] {
            let args = ToolArgs::try_new(json).expect("args fit");
            let text = parse(&args).expect_err(json);
            assert!(text.contains(want), "{json}: {text}");
        }
    }

    /// A source of exactly `bytes` bytes that repeats `unit`, sent as `escaped`.
    fn filled(unit: &str, escaped: &str, bytes: usize) -> ToolArgs {
        const START: &str = "x = 1\n#";
        let rest = bytes - START.len();
        let (count, pad) = (rest / unit.len(), rest % unit.len());
        let json = format!(
            "{{\"code\":\"x = 1\\n#{}{}\"}}",
            escaped.repeat(count),
            "-".repeat(pad)
        );
        ToolArgs::try_new(json).expect("args fit")
    }

    #[test]
    fn the_limit_counts_the_decoded_source_however_it_is_escaped() {
        for (unit, escaped) in [
            ("a", "a"),
            ("\\", "\\\\"),
            ("a", "\\u0061"),
            ("é", "é"),
            ("é", "\\u00e9"),
            ("\u{1f600}", "\\ud83d\\ude00"),
        ] {
            let fits = filled(unit, escaped, MAX_SCRIPT_SOURCE_BYTES);
            let call = parse(&fits).expect(escaped);
            assert_eq!(call.source.as_str().len(), MAX_SCRIPT_SOURCE_BYTES);
            assert!(call.source.as_str().contains(unit));
            let over = filled(unit, escaped, MAX_SCRIPT_SOURCE_BYTES + 1);
            assert_eq!(
                parse(&over).expect_err(escaped),
                "the script is 1048577 bytes; the limit is 1048576 bytes. \
                 Write a large file in parts, one script per part"
            );
        }
    }

    #[test]
    fn a_short_description_is_kept_on_one_line_and_within_its_bound() {
        let args =
            ToolArgs::try_new(r#"{"code":"print(1)","short_description":"read the config files"}"#)
                .expect("args fit");
        let call = parse(&args).expect("valid");
        assert_eq!(
            call.short_description.as_deref(),
            Some("read the config files")
        );
        let args =
            ToolArgs::try_new(r#"{"code":"print(1)","short_description":"  padded\nline  "}"#)
                .expect("args fit");
        let call = parse(&args).expect("valid");
        assert_eq!(call.short_description.as_deref(), Some("padded line"));
        let args =
            ToolArgs::try_new(r#"{"code":"print(1)","short_description":""}"#).expect("args fit");
        let call = parse(&args).expect("valid");
        assert_eq!(call.short_description, None);
        let long = "x".repeat(MAX_DESCRIPTION_BYTES + 1);
        let args = ToolArgs::try_new(format!(
            r#"{{"code":"print(1)","short_description":"{long}"}}"#
        ))
        .expect("args fit");
        let text = parse(&args).expect_err("too long");
        assert!(
            text.contains(&format!("the short_description is {} bytes", long.len())),
            "{text}"
        );
    }

    #[test]
    fn valid_source_is_kept_byte_for_byte() {
        for code in [
            "# options: {\"timeout_ms\": 500, \"max_output_bytes\": 10}\r\nprint(1)\r\n",
            "re.sub(r'\\d+\\\\', \"\"\"q\"\"\", f'{x!r}{{}}')",
            "await tools.run_command(command='cat <<EOF\\n\"a\"\\nEOF')\n\tx\u{2028}",
            "s = '''\n# options: keep this text\n'''",
        ] {
            let args = serde_json::json!({ "code": code }).to_string();
            let call = parse(&ToolArgs::try_new(args).expect("args fit")).expect(code);
            assert_eq!(call.source.as_str(), code);
        }
        let args = ToolArgs::try_new(r##"{"code":"# options: {\"timeout_ms\":500}\nx"}"##);
        let call = parse(&args.expect("args fit")).expect("valid");
        assert_eq!(call.options.timeout(), Some(Duration::from_millis(500)));
    }
}
