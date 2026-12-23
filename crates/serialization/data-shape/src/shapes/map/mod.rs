//! Dicts used as maps: their keys are data, so their values are described as one.
use crate::prelude::*;
use crate::shapes::{Id, MAX_SHAPES, MERGE_SHAPES, SINK, Shapes, shape::Shape};

/// Longest key that can be a field name in structure mode.
const NAME_BYTES: usize = 40;
/// Names of dicts that usually map people or secrets to something.
const KEYED_NAMES: [&str; 14] = [
    "accounts",
    "authors",
    "cookies",
    "credentials",
    "emails",
    "env",
    "environ",
    "headers",
    "keys",
    "members",
    "passwords",
    "secrets",
    "tokens",
    "users",
];
const HIDDEN_NAME: &str = "a key that looks like data";

impl Shapes {
    /// Turns the fields of `dict` into one shape for any key.
    pub(crate) fn fold_fields(&mut self, dict: Id) -> Id {
        if let Some(any) = self.get(dict).and_then(|s| s.any) {
            return any;
        }
        let any = self.push();
        let fields: Vec<Id> = self
            .get(dict)
            .map(|s| s.fields.iter().map(|f| f.shape).collect())
            .unwrap_or_default();
        self.change(dict, |s| s.any = Some(any));
        for field in fields {
            self.merge(any, field);
        }
        any
    }

    /// Adds everything `from` counted to `into`. Depth is bounded by `MAX_DEPTH`.
    fn merge(&mut self, into: Id, from: Id) {
        if into == SINK || from == SINK || into == from {
            return;
        }
        let Some(from) = self.get(from).cloned() else {
            return;
        };
        self.change(into, |s| s.add_counts(&from));
        if let Some(item) = from.item {
            let target = self.item(into);
            self.merge(target, item);
        }
        for field in &from.fields {
            let present = self.get(field.shape).map_or(0, |s| s.present);
            let target = self.field(into, &field.name, &mut 0, 0);
            self.change(target, |s| s.present += present);
            self.merge(target, field.shape);
        }
        // The merged fields already cover what `any` held before it was created.
        if let Some(any) = from.any {
            let target = self.fold_fields(into);
            self.merge(target, any);
        }
    }

    /// Replaces the names of a table's columns by their numbers.
    pub(crate) fn number_fields(&mut self, table: Id) {
        self.change(table, |s| {
            for (at, field) in s.fields.iter_mut().enumerate() {
                field.name = format!("column {}", at + 1).into();
            }
        });
    }

    /// Finds the dicts used as maps before rendering, and hides odd names in structure mode.
    pub(crate) fn find_maps(&mut self, mode: Mode) {
        self.limit = MAX_SHAPES + MERGE_SHAPES;
        for at in 1..self.all.len() {
            let id = Id(at);
            let Some(shape) = self.get(id) else { continue };
            if shape.any.is_none() && self.is_map(shape, mode) {
                self.fold_fields(id);
            }
        }
        if mode == Mode::Structure {
            for id in self.keyed_dicts() {
                self.fold_fields(id);
            }
            for shape in &mut self.all {
                let few = shape.is_few();
                for field in shape.fields.iter_mut().filter(|f| !is_name(&f.name, few)) {
                    field.name = HIDDEN_NAME.into();
                }
            }
        }
    }

    /// Dicts under a name such as `users`, whose own keys are then likely data.
    fn keyed_dicts(&self) -> Vec<Id> {
        let keyed = |name: &str| {
            KEYED_NAMES
                .iter()
                .any(|known| name.to_ascii_lowercase().ends_with(known))
        };
        let fields = self
            .all
            .iter()
            .flat_map(|shape| &shape.fields)
            .filter(|f| keyed(&f.name));
        fields
            .map(|field| field.shape)
            .filter(|id| {
                self.get(*id)
                    .is_some_and(|s| s.any.is_none() && !s.fields.is_empty())
            })
            .collect()
    }

    fn is_map(&self, shape: &Shape, mode: Mode) -> bool {
        let fields: Vec<&Shape> = shape
            .fields
            .iter()
            .filter_map(|f| self.get(f.shape))
            .collect();
        let present: u64 = fields.iter().map(|f| f.present).sum();
        let slots = shape.read_dicts.saturating_mul(fields.len() as u64);
        // Many dicts that rarely share a key.
        if shape.read_dicts >= 8 && fields.len() >= 8 && present.saturating_mul(6) < slots {
            return true;
        }
        if mode == Mode::Full || fields.is_empty() {
            return false;
        }
        let few = shape.is_few();
        let odd = shape
            .fields
            .iter()
            .filter(|f| !is_name(&f.name, few))
            .count();
        let sparse =
            shape.read_dicts >= 8 && fields.len() >= 3 && present.saturating_mul(3) < slots;
        odd * 2 >= fields.len() || sparse || self.is_repeated(&fields, few)
    }

    /// Whether all values are the same kind of record or, in dicts seen a few times, scalar.
    fn is_repeated(&self, fields: &[&Shape], few: bool) -> bool {
        let all = |same: fn(&Shape) -> bool| fields.iter().all(|f| same(f));
        let scalars = all(|f| f.strings == f.count)
            || all(|f| f.ints == f.count)
            || all(|f| f.floats == f.count)
            || all(|f| f.bools == f.count);
        few && fields.len() >= 3 && scalars
            || fields.len() >= 2 && all(|f| f.dicts == f.count) && self.alike(fields)
    }

    /// Whether all these dicts have the same fields, as the records of a map do.
    fn alike(&self, dicts: &[&Shape]) -> bool {
        let names = |s: &Shape| {
            let mut names: Vec<u64> = s.fields.iter().map(|f| f.hash).collect();
            names.sort_unstable();
            names
        };
        let mut all = dicts.iter().map(|s| names(s));
        all.next()
            .is_some_and(|first| !first.is_empty() && all.all(|other| other == first))
    }
}

impl Shape {
    /// Whether too few dicts were seen for repeated keys to prove that they are names.
    fn is_few(&self) -> bool {
        self.dicts < 4
    }

    fn add_counts(&mut self, from: &Self) {
        if from.ints > 0 {
            self.int_range.grow(self.ints == 0, from.int_range.low);
            self.int_range.grow(false, from.int_range.high);
        }
        if from.floats > 0 {
            self.float_range
                .grow(self.floats == 0, from.float_range.low);
            self.float_range.grow(false, from.float_range.high);
        }
        if from.lists > 0 {
            self.list_len.grow(self.lists == 0, from.list_len.low);
            self.list_len.grow(false, from.list_len.high);
        }
        if from.dicts > 0 {
            self.dict_len.grow(self.dicts == 0, from.dict_len.low);
            self.dict_len.grow(false, from.dict_len.high);
        }
        self.count += from.count;
        self.nulls += from.nulls;
        self.bools += from.bools;
        self.ints += from.ints;
        self.big_ints += from.big_ints;
        self.floats += from.floats;
        self.nans += from.nans;
        self.strings += from.strings;
        self.longest = self.longest.max(from.longest);
        self.tally.merge(&from.tally);
        for (name, count) in &from.others {
            if let Some(other) = self.others.iter_mut().find(|o| o.0 == *name) {
                other.1 += count;
            } else {
                self.others.push((name, *count));
            }
        }
        self.lists += from.lists;
        self.dicts += from.dicts;
        self.read_dicts += from.read_dicts;
    }
}

/// Whether a key reads like a field name rather than a user, token, path or address.
///
/// `strict` is for dicts seen only a few times, where nothing else tells names from data.
pub(crate) fn is_name(key: &str, strict: bool) -> bool {
    let digits = key.bytes().filter(u8::is_ascii_digit).count();
    let longest_word = key
        .split(|c: char| !c.is_ascii_alphanumeric())
        .map(str::len)
        .max()
        .unwrap_or_default();
    key.len() <= NAME_BYTES
        && key.starts_with(|c: char| c.is_ascii_alphabetic() || "_$@#".contains(c))
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-$@#. ".contains(&b))
        && !key.get(1..).is_some_and(|rest| rest.contains('@'))
        && digits <= if strict { 0 } else { 3 }
        && longest_word <= if strict { 20 } else { 24 }
}
