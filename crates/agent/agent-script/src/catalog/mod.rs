//! The typed declarations of the script API, shared by the checker and the prompt.
use crate::prelude::*;

use std::collections::BTreeSet;

use agent::{BodyKind, FieldType, OutputKind, Presence, ToolSignature};

pub(crate) use names::nearest;

mod names;
mod schema;

/// Most description bytes one tool keeps in the declarations.
const MAX_INLINE_DOC: usize = 1024;
/// Most description bytes all tools together keep in the declarations.
const MAX_TOTAL_DOCS: usize = 8 * 1024;
/// Most bytes `describe_tool` returns.
const MAX_FULL_DOC: usize = 4 * 1024;

const HEADER: &str = "from typing import Any, Literal, NotRequired, TypedDict, overload\n\n";

const HELPERS: &str = r#"
class _read_output_result(TypedDict):
    text: str
    next_offset: int | None  # pass as offset to read on; None at the end
    capture: Literal["complete", "capped", "incomplete", "missing"]
    retained_start: int
    captured_bytes: int
    original_bytes: int | None
    truncated: bool  # some of the output was never kept
    lossy_utf8: bool

class _call(TypedDict):
    call_id: str
    turn_id: str
    ordinal: int
    tool: str
    subject: str
    status: str  # "ok", "error" (also a nonzero exit), "denied", "running", ...
    started: bool  # False means it had no effect
    exitCode: int | None
    summary: str
    duration_ms: int | None
    partial_effects: bool
    captured_bytes: int | None
    truncated: bool
    calls: int | None  # how many calls a script made

class _calls_page(TypedDict):
    rows: list[_call]
    total: int
    high_water: int
    next_cursor: str | None  # pass as cursor to read on; None at the end

def store(key: str, value: object, /) -> None: ...  # kept for later scripts if this script succeeds
def load(key: str, /) -> Any: ...  # None when absent
def delete(key: str, /) -> None: ...
def describe_tool(name: str, /) -> str: ...
@overload
def read_output(call_id: str, /, *, kind: Literal["output"] = ..., offset: int = ..., limit: int = ...) -> _read_output_result: ...
@overload  # the calls of a script, by its call id, or the scripts of a turn, by its turn id
def read_output(id: str, /, *, kind: Literal["calls", "scripts"], limit: int = ..., cursor: str | None = ...) -> _calls_page: ...
"#;

/// A tool left out of the script API, and why.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OmittedTool {
    name: String,
    reason: String,
}

impl OmittedTool {
    /// Returns the registry name of the tool.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns why no declaration exists.
    pub fn reason(&self) -> &str {
        &self.reason
    }
}

/// The callable tools of one mode, as Python declarations.
#[derive(Clone, Debug)]
pub struct ScriptCatalog {
    names: Vec<String>,
    stubs: String,
    omitted: Vec<OmittedTool>,
}

impl ScriptCatalog {
    /// Declares every tool of `callables` that Python can call.
    ///
    /// The result depends only on the set, not on its order. A tool with an
    /// unusable name or schema is listed in [`Self::omitted`] and never
    /// affects another tool.
    pub fn new(callables: &CallableSet) -> Self {
        let mut tools = callables.descriptors().iter().collect::<Vec<_>>();
        tools.sort_by(|left, right| left.name().cmp(right.name()));
        let mut catalog = Self {
            names: Vec::new(),
            stubs: HEADER.to_owned(),
            omitted: Vec::new(),
        };
        let mut methods = String::new();
        let mut types = BTreeSet::new();
        let mut docs = MAX_TOTAL_DOCS;
        for tool in tools {
            match declare(tool, &mut docs) {
                Ok(declared) if types.is_disjoint(&declared.type_names) => {
                    types.extend(declared.type_names);
                    catalog.stubs.push_str(&declared.types);
                    methods.push_str(&declared.method);
                    catalog.names.push(tool.name().as_str().to_owned());
                }
                Ok(_) => catalog.omit(tool, "its type names collide with another tool's"),
                Err(error) => catalog.omit(tool, &error.to_string()),
            }
        }
        catalog.stubs.push_str("class _Tools:\n");
        catalog.stubs.push_str(if methods.is_empty() {
            "    pass\n"
        } else {
            &methods
        });
        catalog.stubs.push_str("\ntools: _Tools\n");
        catalog.stubs.push_str(HELPERS);
        catalog
    }

    /// Returns the callable names, sorted.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Returns the declarations as a Python stub file.
    pub fn stubs(&self) -> &str {
        &self.stubs
    }

    /// Returns the tools that could not be declared.
    pub fn omitted(&self) -> &[OmittedTool] {
        &self.omitted
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.names
            .binary_search_by(|entry| entry.as_str().cmp(name))
            .is_ok()
    }

    fn omit(&mut self, tool: &ToolDescriptor, reason: &str) {
        self.omitted.push(OmittedTool {
            name: tool.name().as_str().to_owned(),
            reason: reason.to_owned(),
        });
    }
}

/// Returns the documentation `describe_tool` serves for one callable tool.
pub(crate) fn full_description(tool: &ToolDescriptor) -> String {
    clip(tool.description(), MAX_FULL_DOC, |omitted| {
        format!("\n({omitted} bytes omitted)")
    })
}

/// The key a tool's text body has in its result.
pub(crate) fn body_key(tool: &ToolDescriptor) -> &'static str {
    match tool.output() {
        OutputKind::Process => "output",
        OutputKind::Text | OutputKind::Diff => "text",
    }
}

struct Declared {
    types: String,
    type_names: BTreeSet<String>,
    method: String,
}

fn declare(tool: &ToolDescriptor, docs: &mut usize) -> Result<Declared, Error> {
    let name = tool.name().as_str();
    if !names::is_identifier(name) {
        return Err(script_err!(
            InvalidTool,
            "its name is not a python identifier"
        ));
    }
    let input = schema::input(tool.input_schema(), &format!("_{name}"))?;
    let mut types = input.types;
    let result = match tool.signature() {
        Some(signature) => {
            let result = format!("_{name}_result");
            types.push_str(&result_type(&result, tool, signature)?);
            result
        }
        None => "Any".to_owned(),
    };
    let mut lines = vec![inline_description(tool, docs)];
    lines.extend(input.docs);
    if tool.signature().is_none() {
        lines.push("The result type is unknown: print it before relying on its shape.".to_owned());
    }
    let mut method = format!("    async def {name}(self");
    if !input.parameters.is_empty() {
        method.push_str(&format!(", *, {}", input.parameters.join(", ")));
    }
    method.push_str(&format!(") -> {result}:\n"));
    for line in lines.iter().flat_map(|text| text.lines()) {
        let line = line.replace(char::is_control, " ");
        method.push_str(&format!("        # {line}\n"));
    }
    method.push_str("        ...\n");
    let type_names = types
        .lines()
        .filter_map(|line| {
            line.strip_prefix("class ")?
                .split_once('(')
                .map(|(name, _)| name)
        })
        .map(str::to_owned)
        .collect();
    Ok(Declared {
        types,
        type_names,
        method,
    })
}

fn result_type(
    name: &str,
    tool: &ToolDescriptor,
    signature: &ToolSignature,
) -> Result<String, Error> {
    let body = body_key(tool);
    let mut text = format!("class {name}(TypedDict):\n    call_id: str\n");
    for field in signature.output() {
        let reserved = ["call_id", "truncated", "output_ref"].contains(&field.name())
            || (signature.body() == BodyKind::Text && field.name() == body);
        if reserved || !names::is_identifier(field.name()) {
            return Err(script_err!(InvalidTool, "a result field name is unusable"));
        }
        let ty = match field.ty() {
            FieldType::Bool => "bool",
            FieldType::Int => "int",
            FieldType::Text => "str",
        };
        let optional = match field.presence() {
            Presence::Required => "",
            Presence::Optional => " | None",
        };
        text.push_str(&format!("    {}: {ty}{optional}", field.name()));
        if !field.doc().is_empty() {
            text.push_str(&format!("  # {}", field.doc()));
        }
        text.push('\n');
    }
    if signature.body() == BodyKind::Text {
        text.push_str(&format!(
            "    {body}: str  # the start only, with truncated set, when over 8 MiB\n"
        ));
    }
    text.push_str("    output_ref: str | None  # call id for read_output, when output was kept\n");
    text.push_str(
        "    truncated: bool  # requested data is missing; narrow the call or use read_output\n\n",
    );
    Ok(text)
}

/// Returns the description within the per-tool and remaining shared budgets.
fn inline_description(tool: &ToolDescriptor, docs: &mut usize) -> String {
    let limit = MAX_INLINE_DOC.min(*docs);
    let text = clip(tool.description(), limit, |omitted| {
        format!(
            " ({omitted} more bytes: describe_tool(\"{}\"))",
            tool.name().as_str()
        )
    });
    *docs = docs.saturating_sub(tool.description().len().min(limit));
    text
}

fn clip(text: &str, limit: usize, note: impl FnOnce(usize) -> String) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let kept = text
        .get(..text.floor_char_boundary(limit))
        .unwrap_or_default();
    format!("{kept}{}", note(text.len() - kept.len()))
}

/// Joins the lines of `text` so it fits one comment.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests;
