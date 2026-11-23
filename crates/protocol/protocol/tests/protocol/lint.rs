//! S3-2 §6.1 derive lint: wire types use no serde feature postcard cannot
//! carry and no platform-sized or float field types.
use std::{fs, path::Path};

const FORBIDDEN_TYPES: &[&str] = &[
    "usize", "isize", "f32", "f64", "HashMap", "HashSet", "RawValue",
];

fn sources(dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(dir).expect("read src") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let text = fs::read_to_string(&path).expect("read source");
            out.push((path.display().to_string(), text));
        }
    }
}

pub(crate) fn all_sources() -> Vec<(String, String)> {
    let mut out = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut out);
    assert!(out.len() > 10, "found the crate sources");
    out
}

/// Items following a `derive(...Serialize|Deserialize...)`, up to the end
/// of their braces or semicolon.
pub(crate) fn derived_items(text: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("#[derive(") {
        let after = &rest[start..];
        let derive_end = after.find(")]").expect("derive closes");
        let derive = &after[..derive_end];
        let body_start = derive_end + 2;
        if derive.contains("Serialize") || derive.contains("Deserialize") {
            let item = &after[body_start..];
            let mut depth = 0_i32;
            let mut end = item.len();
            for (index, ch) in item.char_indices() {
                match ch {
                    '{' | '(' => depth += 1,
                    '}' | ')' => {
                        depth -= 1;
                        if depth == 0 && ch == '}' {
                            end = index + 1;
                            break;
                        }
                    }
                    ';' if depth == 0 => {
                        end = index + 1;
                        break;
                    }
                    _ => {}
                }
            }
            items.push(item[..end].to_owned());
        }
        rest = &after[derive_end..];
    }
    items
}

#[test]
fn serde_attributes_are_limited_to_deny_unknown_fields() {
    for (path, text) in all_sources() {
        for (index, line) in text.lines().enumerate() {
            if let Some(position) = line.find("#[serde(") {
                let attribute = &line[position..];
                assert_eq!(
                    attribute.trim_end(),
                    "#[serde(deny_unknown_fields)]",
                    "{path}:{} forbidden serde attribute",
                    index + 1
                );
            }
        }
    }
}

#[test]
fn wire_types_have_no_forbidden_field_types() {
    let mut checked = 0;
    for (path, text) in all_sources() {
        for item in derived_items(&text) {
            checked += 1;
            let code: String = item
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            for forbidden in FORBIDDEN_TYPES {
                let found = code
                    .split(|c: char| !c.is_alphanumeric() && c != '_')
                    .any(|token| token == *forbidden);
                assert!(!found, "{path}: `{forbidden}` in wire type:\n{code}");
            }
        }
    }
    assert!(checked > 100, "lint saw the wire types ({checked})");
}

#[test]
fn derive_lint_detects_a_forbidden_type() {
    let sample = "#[derive(Serialize)]\npub struct Bad {\n    pub len: usize,\n}\n";
    let items = derived_items(sample);
    assert_eq!(items.len(), 1);
    assert!(items[0].contains("usize"));
}
