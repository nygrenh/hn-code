//! Results of the shape each built-in tool declares.
use agent::{FieldValue, Records, ScriptResult, Truncation};

pub fn records(names: &[&str], rows: impl IntoIterator<Item = Vec<FieldValue>>) -> FieldValue {
    let mut records = Records::new(names.iter().copied());
    rows.into_iter().for_each(|row| records.push(row).unwrap());
    FieldValue::Records(records)
}

pub fn text(text: &str) -> FieldValue {
    FieldValue::Text(text.to_owned())
}

/// The fields of `tool`'s result around `body`.
fn fields(tool: &str, args: &str, body: &str) -> Vec<(&'static str, FieldValue)> {
    use FieldValue::{Bool, Int, Null};
    let args: serde_json::Value = serde_json::from_str(args).unwrap();
    let path = args["path"].as_str().unwrap_or("a.txt");
    let size = || Int(i64::try_from(body.len()).unwrap());
    let changes = || records(&["line", "added", "removed"], [vec![Int(1); 3]]);
    match tool {
        "read_file" => vec![
            ("path", text(path)),
            ("first_line", Int(1)),
            ("total_lines", Int(1)),
            ("size", size()),
            ("next_offset", Null),
        ],
        "run_command" => vec![
            ("exit_code", Int(0)),
            ("signal", Null),
            ("size", size()),
            ("duration_ms", Int(5)),
            ("hint", Null),
        ],
        "search" => vec![
            (
                "matches",
                records(
                    &["path", "line", "text"],
                    [vec![text("a.txt"), Int(1), text(body)]],
                ),
            ),
            ("total", Int(1)),
            (
                "counts",
                records(&["path", "count"], [vec![text("a.txt"), Int(1)]]),
            ),
            ("skipped", Int(0)),
            ("cut_lines", Int(0)),
        ],
        "find_files" => vec![(
            "files",
            records(&["path", "size"], [vec![text("a.txt"), size()]]),
        )],
        "edit" | "write" => {
            let mut fields = vec![
                ("path", text(path)),
                ("added", Int(1)),
                ("removed", Int(1)),
                ("changes", changes()),
            ];
            fields.extend((tool == "write").then_some(("created", Bool(true))));
            fields
        }
        _ => Vec::new(),
    }
}

fn result(truncation: Truncation, tool: &str, args: &str, body: &str) -> ScriptResult {
    fields(tool, args, body)
        .into_iter()
        .try_fold(ScriptResult::new(truncation), |result, (name, value)| {
            result.with_field(name, value)
        })
        .and_then(|result| result.with_text(body))
        .unwrap()
}

pub fn whole(tool: &str, args: &str, body: &str) -> ScriptResult {
    result(Truncation::Complete, tool, args, body)
}

pub fn cut(tool: &str, args: &str, reason: &str) -> ScriptResult {
    let result = result(Truncation::Truncated, tool, args, "");
    result.with_reason(reason).unwrap()
}

/// Arguments of `tool` as a script writes them.
pub fn args(tool: &str) -> &'static str {
    match tool {
        "run_command" => "command='make'",
        "search" => "pattern='a'",
        "find_files" => "",
        "edit" => "path='a.txt', old='a', new='b'",
        "write" => "path='a.txt', content='b'",
        _ => "path='a.txt'",
    }
}
