//! G-063: no client-to-master body carries an actor; the master attributes
//! actors from the authenticated device (S3-2 §8.3).
//!
//! Each client kind in [`KINDS`] is serialized through a name recorder; the
//! recorded type names seed a closure over the crate's serde-derived items,
//! so enum variants and `None` fields the samples leave unexercised are
//! still checked.
use std::collections::{BTreeMap, BTreeSet};

use hn_code_protocol::*;
use serde::ser::{self, Serialize};

use crate::bodies::client_bodies;
use crate::lint::{all_sources, derived_items};
use crate::server_bodies::server_bodies;

/// The one wire type that names an actor.
const ACTOR_TYPE: &str = "WireActor";

/// Serde names seen while serializing a value: types, variants and fields.
#[derive(Debug, Default)]
struct Names {
    types: BTreeSet<&'static str>,
    fields: BTreeSet<&'static str>,
}

#[derive(Debug)]
struct RecordError(String);

impl std::fmt::Display for RecordError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for RecordError {}

impl ser::Error for RecordError {
    fn custom<T: std::fmt::Display>(message: T) -> Self {
        Self(message.to_string())
    }
}

struct Recorder<'a>(&'a mut Names);

type Done = Result<(), RecordError>;

macro_rules! leaves {
    ($($method:ident: $ty:ty),+ $(,)?) => {
        $(fn $method(self, _value: $ty) -> Done {
            Ok(())
        })+
    };
}

impl<'a> ser::Serializer for Recorder<'a> {
    type Ok = ();
    type Error = RecordError;
    type SerializeSeq = Self;
    type SerializeTuple = Self;
    type SerializeTupleStruct = Self;
    type SerializeTupleVariant = Self;
    type SerializeMap = Self;
    type SerializeStruct = Self;
    type SerializeStructVariant = Self;

    leaves!(
        serialize_bool: bool, serialize_i8: i8, serialize_i16: i16, serialize_i32: i32,
        serialize_i64: i64, serialize_u8: u8, serialize_u16: u16, serialize_u32: u32,
        serialize_u64: u64, serialize_f32: f32, serialize_f64: f64, serialize_char: char,
        serialize_str: &str, serialize_bytes: &[u8],
    );

    fn serialize_none(self) -> Done {
        Ok(())
    }

    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Done {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Done {
        Ok(())
    }

    fn serialize_unit_struct(self, name: &'static str) -> Done {
        self.0.types.insert(name);
        Ok(())
    }

    fn serialize_unit_variant(
        self,
        name: &'static str,
        _index: u32,
        _variant: &'static str,
    ) -> Done {
        self.0.types.insert(name);
        Ok(())
    }

    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        name: &'static str,
        value: &T,
    ) -> Done {
        self.0.types.insert(name);
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        name: &'static str,
        _index: u32,
        _variant: &'static str,
        value: &T,
    ) -> Done {
        self.0.types.insert(name);
        value.serialize(self)
    }

    fn serialize_seq(self, _len: Option<usize>) -> Result<Self, RecordError> {
        Ok(self)
    }

    fn serialize_tuple(self, _len: usize) -> Result<Self, RecordError> {
        Ok(self)
    }

    fn serialize_tuple_struct(self, name: &'static str, _len: usize) -> Result<Self, RecordError> {
        self.0.types.insert(name);
        Ok(self)
    }

    fn serialize_tuple_variant(
        self,
        name: &'static str,
        _index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self, RecordError> {
        self.0.types.insert(name);
        Ok(self)
    }

    fn serialize_map(self, _len: Option<usize>) -> Result<Self, RecordError> {
        Ok(self)
    }

    fn serialize_struct(self, name: &'static str, _len: usize) -> Result<Self, RecordError> {
        self.0.types.insert(name);
        Ok(self)
    }

    fn serialize_struct_variant(
        self,
        name: &'static str,
        _index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self, RecordError> {
        self.0.types.insert(name);
        Ok(self)
    }
}

impl Recorder<'_> {
    fn element<T: ?Sized + Serialize>(&mut self, value: &T) -> Done {
        value.serialize(Recorder(self.0))
    }

    fn field<T: ?Sized + Serialize>(&mut self, key: &'static str, value: &T) -> Done {
        self.0.fields.insert(key);
        self.element(value)
    }
}

impl ser::SerializeSeq for Recorder<'_> {
    type Ok = ();
    type Error = RecordError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Done {
        self.element(value)
    }
    fn end(self) -> Done {
        Ok(())
    }
}

impl ser::SerializeTuple for Recorder<'_> {
    type Ok = ();
    type Error = RecordError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Done {
        self.element(value)
    }
    fn end(self) -> Done {
        Ok(())
    }
}

impl ser::SerializeTupleStruct for Recorder<'_> {
    type Ok = ();
    type Error = RecordError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Done {
        self.element(value)
    }
    fn end(self) -> Done {
        Ok(())
    }
}

impl ser::SerializeTupleVariant for Recorder<'_> {
    type Ok = ();
    type Error = RecordError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Done {
        self.element(value)
    }
    fn end(self) -> Done {
        Ok(())
    }
}

impl ser::SerializeMap for Recorder<'_> {
    type Ok = ();
    type Error = RecordError;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Done {
        self.element(key)
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Done {
        self.element(value)
    }
    fn end(self) -> Done {
        Ok(())
    }
}

impl ser::SerializeStruct for Recorder<'_> {
    type Ok = ();
    type Error = RecordError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, key: &'static str, value: &T) -> Done {
        self.field(key, value)
    }
    fn end(self) -> Done {
        Ok(())
    }
}

impl ser::SerializeStructVariant for Recorder<'_> {
    type Ok = ();
    type Error = RecordError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, key: &'static str, value: &T) -> Done {
        self.field(key, value)
    }
    fn end(self) -> Done {
        Ok(())
    }
}

fn record<T: Serialize>(value: &T) -> Names {
    let mut names = Names::default();
    value
        .serialize(Recorder(&mut names))
        .expect("recorder accepts every dto");
    names
}

/// Whether a field name attributes an action to someone.
fn is_actor_field(name: &str) -> bool {
    name == "by" || name.ends_with("_by") || name.contains("actor")
}

fn identifiers(code: &str) -> impl Iterator<Item = &str> {
    code.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|token| !token.is_empty())
}

/// Serde-derived items of the crate by type name, comments stripped.
fn derived_by_name() -> BTreeMap<String, Vec<String>> {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (_path, text) in all_sources() {
        for item in derived_items(&text) {
            let code: String = item
                .lines()
                .filter(|line| {
                    let line = line.trim_start();
                    !line.starts_with("//") && !line.starts_with("#[")
                })
                .collect::<Vec<_>>()
                .join("\n");
            let Some(name) = item_name(&code) else {
                continue;
            };
            map.entry(name).or_default().push(code);
        }
    }
    map
}

/// The name of a `struct` or `enum` item.
fn item_name(code: &str) -> Option<String> {
    let mut tokens = identifiers(code);
    tokens
        .by_ref()
        .find(|token| matches!(*token, "struct" | "enum"))?;
    tokens.next().map(str::to_owned)
}

/// Field names declared in an item: identifiers directly followed by one `:`.
fn declared_fields(code: &str) -> Vec<String> {
    let mut fields = Vec::new();
    for line in code.lines() {
        let line = line.trim_start().trim_start_matches("pub ");
        if let Some((name, rest)) = line.split_once(':')
            && !rest.starts_with(':')
            && !name.is_empty()
            && name.chars().all(|c| c.is_alphanumeric() || c == '_')
        {
            fields.push(name.to_owned());
        }
    }
    fields
}

/// Every serde-derived item reachable from `roots` through type names.
fn closure<'a>(
    items: &'a BTreeMap<String, Vec<String>>,
    roots: impl IntoIterator<Item = &'a str>,
) -> BTreeMap<&'a str, &'a [String]> {
    let mut reached = BTreeMap::new();
    let mut pending: Vec<&str> = roots.into_iter().collect();
    while let Some(name) = pending.pop() {
        let Some((name, codes)) = items.get_key_value(name) else {
            continue;
        };
        if reached.insert(name.as_str(), codes.as_slice()).is_some() {
            continue;
        }
        for code in codes {
            pending.extend(identifiers(code).filter(|token| items.contains_key(*token)));
        }
    }
    reached
}

/// Actor-carrying items in the closure of `roots`, as `Type: reason`.
fn actor_findings<'a>(
    items: &'a BTreeMap<String, Vec<String>>,
    roots: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    let mut findings = Vec::new();
    for (name, codes) in closure(items, roots) {
        if name == ACTOR_TYPE {
            findings.push(format!("{name}: is the actor type"));
            continue;
        }
        for code in codes {
            if identifiers(code).any(|token| token == ACTOR_TYPE) {
                findings.push(format!("{name}: names {ACTOR_TYPE}"));
            }
            for field in declared_fields(code) {
                if is_actor_field(&field) {
                    findings.push(format!("{name}: actor field `{field}`"));
                }
            }
        }
    }
    findings
}

/// Serde names of one sample body per client-to-master kind in [`KINDS`].
fn client_kind_names() -> Vec<(Kind, Names)> {
    let bodies = client_bodies();
    KINDS
        .iter()
        .filter(|info| info.direction.allows(Direction::ClientToServer))
        .map(|info| {
            let body = bodies
                .iter()
                .find(|body| body.kind() == info.kind)
                .unwrap_or_else(|| panic!("no sample body for client kind {}", info.name));
            (info.kind, record(body))
        })
        .collect()
}

#[test]
fn no_client_body_serializes_an_actor_type_or_field() {
    let kinds = client_kind_names();
    assert!(kinds.len() > 50, "every client kind was checked");
    for (kind, names) in kinds {
        assert!(
            !names.types.contains(ACTOR_TYPE),
            "{kind} body serializes {ACTOR_TYPE}"
        );
        let actor_fields: Vec<_> = names
            .fields
            .iter()
            .filter(|field| is_actor_field(field))
            .collect();
        assert!(
            actor_fields.is_empty(),
            "{kind} body has actor fields {actor_fields:?}"
        );
    }
}

#[test]
fn no_type_reachable_from_a_client_body_declares_an_actor() {
    let items = derived_by_name();
    let kinds = client_kind_names();
    let roots: BTreeSet<&str> = kinds
        .iter()
        .flat_map(|(_kind, names)| names.types.iter().copied())
        .collect();
    let reached = closure(&items, roots.iter().copied());
    assert!(
        reached.len() > 60,
        "closure reached the client types ({})",
        reached.len()
    );
    let findings = actor_findings(&items, roots);
    assert!(
        findings.is_empty(),
        "client bodies carry actors:\n{}",
        findings.join("\n")
    );
}

#[test]
fn recorder_sees_the_actor_type_in_server_bodies() {
    let seen = server_bodies()
        .iter()
        .any(|body| record(body).types.contains(ACTOR_TYPE));
    assert!(
        seen,
        "server samples attribute actors, so the recorder must see one"
    );
}

#[test]
fn closure_flags_an_actor_reached_through_a_server_body() {
    let items = derived_by_name();
    let findings = actor_findings(&items, ["SessionUpdated"]);
    assert!(
        findings
            .iter()
            .any(|finding| finding.contains("created_by")),
        "{findings:?}"
    );
    assert!(
        findings
            .iter()
            .any(|finding| finding.starts_with(ACTOR_TYPE)),
        "{findings:?}"
    );
}

#[test]
fn actor_field_names_are_recognized() {
    for name in ["by", "created_by", "used_by", "actor", "acting_actor_id"] {
        assert!(is_actor_field(name), "{name}");
    }
    for name in ["bytes", "byte_len", "by_name", "nearby"] {
        assert!(!is_actor_field(name), "{name}");
    }
}
