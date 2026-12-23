//! Result types of tools that declare one.
use crate::prelude::*;

use std::collections::BTreeMap;

use agent::{BodyKind, FieldDecl, FieldType, ItemType, Presence, RecordDecl, ToolSignature};

use super::{body_key, names};

/// Fields every result has.
const COMMON: [&str; 3] = ["call_id", "truncated", "reason"];

/// Declares the result class `name`, and adds the records it uses to `records`.
pub(super) fn declare(
    name: &str,
    tool: &ToolDescriptor,
    signature: &ToolSignature,
    records: &mut BTreeMap<String, String>,
) -> Result<String, Error> {
    let body = (signature.body() == BodyKind::Text).then(|| body_key(tool));
    let mut text = format!("class {name}(_result):\n");
    for decl in signature.output() {
        if COMMON.contains(&decl.name()) || body == Some(decl.name()) {
            return Err(script_err!(InvalidTool, "a result field name is unusable"));
        }
        text.push_str(&field(decl, records)?);
    }
    if let Some(body) = body {
        text.push_str(&format!("    {body}: str\n"));
    } else if signature.output().is_empty() {
        text.push_str("    pass\n");
    }
    text.push('\n');
    Ok(text)
}

fn field(decl: &FieldDecl, records: &mut BTreeMap<String, String>) -> Result<String, Error> {
    if !names::is_identifier(decl.name()) {
        return Err(script_err!(InvalidTool, "a result field name is unusable"));
    }
    let ty = match decl.ty() {
        FieldType::Bool => "bool".to_owned(),
        FieldType::Int => "int".to_owned(),
        FieldType::Text => "str".to_owned(),
        FieldType::List(ItemType::Int) => "list[int]".to_owned(),
        FieldType::List(ItemType::Text) => "list[str]".to_owned(),
        FieldType::List(ItemType::Record(item)) => format!("list[{}]", record(item, records)?),
    };
    let optional = match decl.presence() {
        Presence::Required => "",
        Presence::Optional => " | None",
    };
    let mut line = format!("    {}: {ty}{optional}", decl.name());
    if !decl.doc().is_empty() {
        line.push_str(&format!("  # {}", decl.doc()));
    }
    line.push('\n');
    Ok(line)
}

/// Declares a record once and returns its class name.
fn record(item: &RecordDecl, records: &mut BTreeMap<String, String>) -> Result<String, Error> {
    let name = format!("_{}", item.name());
    if !names::is_identifier(&name) {
        return Err(script_err!(InvalidTool, "a record name is unusable"));
    }
    let mut text = format!("class {name}(TypedDict):\n");
    for decl in item.fields() {
        text.push_str(&field(decl, records)?);
    }
    text.push('\n');
    if records
        .insert(name.clone(), text.clone())
        .is_some_and(|known| known != text)
    {
        return Err(script_err!(
            InvalidTool,
            "it declares one record in two ways"
        ));
    }
    Ok(name)
}
