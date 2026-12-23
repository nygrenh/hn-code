//! Python parameter types from a tool's JSON Schema.
use crate::prelude::*;

use std::collections::BTreeSet;

use serde_json::{Map, Value as Json};

use super::names::is_identifier;

const MAX_DEPTH: usize = 8;
const MAX_TYPES: usize = 32;
const MAX_FIELDS: usize = 64;

/// The declarations one tool's input needs.
pub(super) struct Input {
    /// Class definitions, dependencies first.
    pub(super) types: String,
    /// Keyword parameters, required ones first, each `name: type[ = ...]`.
    pub(super) parameters: Vec<String>,
    /// One documentation line per described or bounded parameter.
    pub(super) docs: Vec<String>,
}

/// Translates `schema`; type names start with `prefix`, which is unique per tool.
pub(super) fn input(schema: &str, prefix: &str) -> Result<Input, Error> {
    let root: Json = serde_json::from_str(schema)
        .map_err(|error| script_err!(InvalidTool, "input schema is not json", error))?;
    let mut types = Types {
        root: &root,
        definitions: String::new(),
        names: BTreeSet::new(),
    };
    let object = root
        .as_object()
        .filter(|object| object.get("type").and_then(Json::as_str) == Some("object"))
        .ok_or_else(|| script_err!(InvalidTool, "input schema is not an object"))?;
    let mut parameters = Vec::new();
    let mut docs = Vec::new();
    for field in fields(object)? {
        let ty = types.python(field.schema, &format!("{prefix}__{}", field.name), 0)?;
        let default = if field.required { "" } else { " = ..." };
        parameters.push(format!("{}: {ty}{default}", field.name));
        if let Some(doc) = describe(&field) {
            docs.push(doc);
        }
    }
    Ok(Input {
        types: types.definitions,
        parameters,
        docs,
    })
}

struct Field<'a> {
    name: &'a str,
    schema: &'a Json,
    required: bool,
}

/// Lists an object's properties, required ones first, each group in name order.
fn fields(object: &Map<String, Json>) -> Result<Vec<Field<'_>>, Error> {
    let required = object
        .get("required")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter_map(Json::as_str)
        .collect::<BTreeSet<_>>();
    let properties = match object.get("properties") {
        None => return Ok(Vec::new()),
        Some(Json::Object(properties)) if properties.len() <= MAX_FIELDS => properties,
        Some(_) => return Err(script_err!(InvalidTool, "input properties are invalid")),
    };
    let mut fields = properties
        .iter()
        .map(|(name, schema)| {
            is_identifier(name)
                .then_some(Field {
                    name,
                    schema,
                    required: required.contains(name.as_str()),
                })
                .ok_or_else(|| {
                    script_err!(InvalidTool, "a parameter name is not a python identifier")
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    fields.sort_by(|left, right| (!left.required, left.name).cmp(&(!right.required, right.name)));
    Ok(fields)
}

fn describe(field: &Field<'_>) -> Option<String> {
    let mut notes = Vec::new();
    if let Some(text) = field.schema.get("description").and_then(Json::as_str) {
        notes.push(super::one_line(text));
    }
    for (key, label) in [
        ("default", "default"),
        ("minimum", "min"),
        ("maximum", "max"),
        ("minLength", "min length"),
        ("maxLength", "max length"),
        ("maxItems", "max items"),
        ("pattern", "pattern"),
    ] {
        if let Some(value) = field.schema.get(key) {
            notes.push(format!("({label} {})", super::one_line(&value.to_string())));
        }
    }
    (!notes.is_empty()).then(|| format!("{}: {}", field.name, notes.join(" ")))
}

struct Types<'a> {
    root: &'a Json,
    definitions: String,
    names: BTreeSet<String>,
}

impl Types<'_> {
    /// Returns the Python type of `schema`, defining classes for nested objects.
    fn python(&mut self, schema: &Json, name: &str, depth: usize) -> Result<String, Error> {
        if depth >= MAX_DEPTH {
            return Err(script_err!(InvalidTool, "input schema nests too deeply"));
        }
        if let Some(target) = schema.get("$ref") {
            let target = target
                .as_str()
                .and_then(|target| target.strip_prefix('#'))
                .and_then(|pointer| self.root.pointer(pointer))
                .cloned()
                .ok_or_else(|| script_err!(InvalidTool, "input schema has an invalid reference"))?;
            return self.python(&target, name, depth + 1);
        }
        if let Some(values) = schema.get("enum").and_then(Json::as_array) {
            return literal(values);
        }
        if let Some(value) = schema.get("const") {
            return literal(std::slice::from_ref(value));
        }
        for key in ["anyOf", "oneOf"] {
            if let Some(options) = schema.get(key).and_then(Json::as_array) {
                return self.union(options.iter().enumerate(), name, depth);
            }
        }
        match schema.get("type") {
            Some(Json::String(ty)) => self.named(ty, schema, name, depth),
            Some(Json::Array(types)) => {
                let options = types
                    .iter()
                    .map(|ty| {
                        let ty = ty
                            .as_str()
                            .ok_or_else(|| script_err!(InvalidTool, "input type is invalid"))?;
                        self.named(ty, schema, name, depth)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                join(options)
            }
            None => Ok("Any".to_owned()),
            Some(_) => Err(script_err!(InvalidTool, "input type is invalid")),
        }
    }

    fn union<'b>(
        &mut self,
        options: impl Iterator<Item = (usize, &'b Json)>,
        name: &str,
        depth: usize,
    ) -> Result<String, Error> {
        let options = options
            .map(|(index, option)| self.python(option, &format!("{name}_{index}"), depth + 1))
            .collect::<Result<Vec<_>, _>>()?;
        join(options)
    }

    fn named(
        &mut self,
        ty: &str,
        schema: &Json,
        name: &str,
        depth: usize,
    ) -> Result<String, Error> {
        Ok(match ty {
            "string" => "str".to_owned(),
            "integer" => "int".to_owned(),
            "number" => "float".to_owned(),
            "boolean" => "bool".to_owned(),
            "null" => "None".to_owned(),
            "array" => match schema.get("items") {
                Some(items) => {
                    let item = self.python(items, &format!("{name}_item"), depth + 1)?;
                    format!("list[{item}]")
                }
                None => "list[Any]".to_owned(),
            },
            "object" => self.object(schema, name, depth)?,
            _ => return Err(script_err!(InvalidTool, "input type is unsupported")),
        })
    }

    fn object(&mut self, schema: &Json, name: &str, depth: usize) -> Result<String, Error> {
        let Some(object) = schema
            .as_object()
            .filter(|object| object.contains_key("properties"))
        else {
            return Ok("dict[str, Any]".to_owned());
        };
        if self.names.len() >= MAX_TYPES || !self.names.insert(name.to_owned()) {
            return Err(script_err!(
                InvalidTool,
                "input schema has too many or colliding types"
            ));
        }
        let mut body = String::new();
        for field in fields(object)? {
            let ty = self.python(field.schema, &format!("{name}__{}", field.name), depth + 1)?;
            let ty = if field.required {
                ty
            } else {
                format!("NotRequired[{ty}]")
            };
            body.push_str(&format!("    {}: {ty}\n", field.name));
        }
        if body.is_empty() {
            body.push_str("    pass\n");
        }
        self.definitions
            .push_str(&format!("class {name}(TypedDict):\n{body}\n"));
        Ok(name.to_owned())
    }
}

fn join(mut options: Vec<String>) -> Result<String, Error> {
    let mut seen = BTreeSet::new();
    options.retain(|option| seen.insert(option.clone()));
    if options.is_empty() {
        return Err(script_err!(InvalidTool, "input type has no options"));
    }
    Ok(options.join(" | "))
}

fn literal(values: &[Json]) -> Result<String, Error> {
    let values = values
        .iter()
        .map(|value| match value {
            Json::Null => Ok("None".to_owned()),
            Json::Bool(true) => Ok("True".to_owned()),
            Json::Bool(false) => Ok("False".to_owned()),
            Json::Number(number) if number.is_i64() => Ok(number.to_string()),
            // A JSON string of printable ASCII is also a Python string literal.
            Json::String(text) if text.chars().all(|c| c == ' ' || c.is_ascii_graphic()) => {
                Ok(value.to_string())
            }
            _ => Err(script_err!(
                InvalidTool,
                "input enum has an unsupported value"
            )),
        })
        .collect::<Result<Vec<_>, _>>()?;
    if values.is_empty() {
        return Err(script_err!(InvalidTool, "input enum is empty"));
    }
    Ok(format!("Literal[{}]", values.join(", ")))
}
