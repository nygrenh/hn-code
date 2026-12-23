//! The merged shape of many structured values, held in a bounded arena.
use crate::prelude::*;
use crate::{
    form::clip,
    shapes::shape::{Field, Shape},
};

pub(crate) mod map;
pub(crate) mod render;

mod kinds;
mod shape;

/// Different keys after which a dict is a map whose keys are data.
pub(crate) const MAX_FIELDS: usize = 60;
/// Shapes held for one description.
const MAX_SHAPES: usize = 2048;
/// Extra shapes for merging map values when rendering.
const MERGE_SHAPES: usize = 1024;
/// Levels described; deeper containers are only counted.
pub(crate) const MAX_DEPTH: usize = 24;
const KEY_BYTES: usize = 60;
/// Key bytes that tell keys apart, so a huge shared key costs little.
const HASHED_KEY_BYTES: usize = 256;

/// Index of a shape in its arena.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Id(usize);

/// Collects whatever did not fit the arena and is never shown.
pub(crate) const SINK: Id = Id(0);
pub(crate) const ROOT: Id = Id(1);

#[derive(Debug)]
pub(crate) struct Shapes {
    all: Vec<Shape>,
    limit: usize,
    serials: u64,
    /// Some nested values had no room and are not described.
    pub(crate) full: bool,
}

impl Shapes {
    pub(crate) fn new() -> Self {
        Self {
            all: vec![Shape::new(), Shape::new()],
            limit: MAX_SHAPES,
            serials: 0,
            full: false,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.all.len()
    }

    pub(crate) fn get(&self, id: Id) -> Option<&Shape> {
        self.all.get(id.0)
    }

    fn change(&mut self, id: Id, change: impl FnOnce(&mut Shape)) {
        if id != SINK
            && let Some(shape) = self.all.get_mut(id.0)
        {
            change(shape);
        }
    }

    fn push(&mut self) -> Id {
        if self.all.len() >= self.limit {
            self.full = true;
            return SINK;
        }
        self.all.push(Shape::new());
        Id(self.all.len() - 1)
    }

    /// A number that is different for every dict read.
    pub(crate) fn next_serial(&mut self) -> u64 {
        self.serials += 1;
        self.serials
    }

    pub(crate) fn item(&mut self, list: Id) -> Id {
        if list == SINK {
            return SINK;
        }
        if let Some(item) = self.get(list).and_then(|s| s.item) {
            return item;
        }
        let item = self.push();
        self.change(list, |s| s.item = Some(item));
        item
    }

    /// The shape for `key` in dict `serial`; `hint` is where the last key was found.
    pub(crate) fn field(&mut self, dict: Id, key: &str, hint: &mut usize, serial: u64) -> Id {
        if dict == SINK {
            return SINK;
        }
        let hash = key_hash(key);
        let (found, fields, any) = match self.get(dict) {
            Some(s) if s.any.is_none() => {
                let next = s
                    .fields
                    .get(*hint)
                    .filter(|f| f.hash == hash)
                    .map(|_| *hint);
                (
                    next.or_else(|| s.fields.iter().position(|f| f.hash == hash)),
                    s.fields.len(),
                    None,
                )
            }
            Some(s) => (None, 0, s.any),
            None => return SINK,
        };
        if let Some(any) = any {
            return any;
        }
        let shape = if let Some(at) = found {
            *hint = at + 1;
            self.get(dict)
                .and_then(|s| s.fields.get(at))
                .map_or(SINK, |f| f.shape)
        } else if fields < MAX_FIELDS {
            let shape = self.push();
            let (name, cut) = clip(key, KEY_BYTES);
            let name = if cut {
                format!("{name}...")
            } else {
                name.to_owned()
            };
            self.change(dict, |s| {
                s.fields.push(Field {
                    hash,
                    name: name.into(),
                    shape,
                })
            });
            *hint = fields + 1;
            shape
        } else {
            return self.fold_fields(dict);
        };
        self.change(shape, |s| {
            if s.serial != serial {
                s.serial = serial;
                s.present += 1;
            }
        });
        shape
    }

    pub(crate) fn mark_unfinished(&mut self, id: Id) {
        self.change(id, |s| s.unfinished = true);
    }

    /// Takes back a dict that was only read in part, so its unread fields do not count as missing.
    pub(crate) fn abandon(&mut self, dict: Id, serial: u64) {
        let fields: Vec<Id> = self
            .get(dict)
            .map(|s| s.fields.iter().map(|f| f.shape).collect())
            .unwrap_or_default();
        self.change(dict, |s| s.read_dicts = s.read_dicts.saturating_sub(1));
        for field in fields {
            self.change(field, |s| {
                if s.serial == serial {
                    s.present = s.present.saturating_sub(1);
                }
            });
        }
    }
}

fn key_hash(key: &str) -> u64 {
    let mut hash = Hash::new();
    key.bytes()
        .take(HASHED_KEY_BYTES)
        .for_each(|byte| hash.byte(byte));
    key.len()
        .to_le_bytes()
        .into_iter()
        .for_each(|byte| hash.byte(byte));
    hash.finish()
}
