//! Rule E12 / S3-2 §6.1: event-record types use no forbidden serde shapes.

use std::{
    fs,
    path::{Path, PathBuf},
};

/// Serde attribute arguments forbidden on any line carrying `serde(`.
const FORBIDDEN_ATTRIBUTES: &[&str] = &[
    "default",
    "flatten",
    "untagged",
    "tag =",
    "content =",
    "skip",
    "other",
];

/// Type fragments that may not appear anywhere in record source.
const FORBIDDEN_TYPES: &[&str] = &["RawValue", "HashMap", "HashSet", "f32", "f64"];

/// Field type fragments forbidden in body/header field declarations (E2).
const FORBIDDEN_FIELD_TYPES: &[&str] = &["usize", "isize"];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("source directory is readable") {
        let path = entry.expect("directory entry is readable").path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name == "tests") {
                continue;
            }
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

fn sources() -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    rust_files(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    assert!(files.len() > 10, "lint must see the crate sources");
    files
        .into_iter()
        .map(|path| {
            let text = fs::read_to_string(&path).expect("source is readable");
            (path, text)
        })
        .collect()
}

/// A field declaration line: optional `pub`, a snake_case name, `:` and a type.
fn field_type(line: &str) -> Option<&str> {
    let line = line
        .trim_start()
        .strip_prefix("pub(crate) ")
        .unwrap_or(line.trim_start());
    let line = line.strip_prefix("pub ").unwrap_or(line);
    let (name, rest) = line.split_once(':')?;
    let is_field_name = !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
    (is_field_name && !rest.starts_with(':') && rest.trim_end().ends_with(',')).then_some(rest)
}

/// Forbidden fragments on one source line (comments stripped).
fn line_findings(line: &str) -> Vec<&'static str> {
    let code = line.split("//").next().unwrap_or_default();
    let attribute = code.contains("serde(");
    let mut found: Vec<&'static str> = FORBIDDEN_TYPES
        .iter()
        .chain(FORBIDDEN_ATTRIBUTES.iter().filter(|_| attribute))
        .filter(|pattern| code.contains(**pattern))
        .copied()
        .collect();
    if let Some(field_type) = field_type(code) {
        found.extend(
            FORBIDDEN_FIELD_TYPES
                .iter()
                .filter(|pattern| field_type.contains(**pattern)),
        );
    }
    found
}

#[test]
fn lint_detects_forbidden_attributes_and_types() {
    assert_eq!(line_findings("    #[serde(default)]"), ["default"]);
    assert_eq!(line_findings("#[serde(tag = \"t\")]"), ["tag ="]);
    assert_eq!(line_findings("    pub ratio: f64,"), ["f64"]);
    assert_eq!(line_findings("    pub count: usize,"), ["usize"]);
    assert!(line_findings("    entries.find(|entry| entry.tag == tag)").is_empty());
    assert!(line_findings("    #[serde(with = \"serde_base::byte_buf\")]").is_empty());
}

#[test]
fn no_forbidden_serde_attributes_or_types_in_event_records() {
    let mut findings = Vec::new();
    for (path, text) in sources() {
        for (number, line) in text.lines().enumerate() {
            for pattern in line_findings(line) {
                findings.push(format!("{}:{}: {pattern}", path.display(), number + 1));
            }
        }
    }
    assert!(
        findings.is_empty(),
        "forbidden serde usage:\n{}",
        findings.join("\n")
    );
}

#[test]
fn field_type_detector_finds_usize_fields() {
    assert_eq!(field_type("    pub count: usize,"), Some(" usize,"));
    assert_eq!(field_type("        round: u32,"), Some(" u32,"));
    assert_eq!(
        field_type("    TooLarge { size: usize, max: usize },"),
        None
    );
    assert_eq!(field_type("use std::fmt;"), None);
}
