//! One shape, and counting single values into it.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;
use crate::{
    form::Level,
    shapes::{Id, Shapes},
    tally::{KINDS, Tally},
};

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Range<T> {
    pub(crate) low: T,
    pub(crate) high: T,
}

impl<T: PartialOrd + Copy> Range<T> {
    pub(super) fn grow(&mut self, first: bool, value: T) {
        if first || value < self.low {
            self.low = value;
        }
        if first || value > self.high {
            self.high = value;
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Field {
    pub(super) hash: u64,
    pub(crate) name: Box<str>,
    pub(crate) shape: Id,
}

#[derive(Clone, Debug)]
pub(crate) struct Shape {
    pub(crate) count: u64,
    pub(crate) nulls: u64,
    pub(crate) bools: u64,
    pub(crate) ints: u64,
    pub(crate) int_range: Range<i64>,
    pub(crate) big_ints: u64,
    pub(crate) floats: u64,
    pub(crate) float_range: Range<f64>,
    pub(crate) nans: u64,
    pub(crate) strings: u64,
    pub(crate) longest: usize,
    pub(crate) tally: Tally,
    pub(crate) others: Vec<(&'static str, u64)>,
    pub(crate) lists: u64,
    pub(crate) list_len: Range<usize>,
    pub(crate) item: Option<Id>,
    /// The longest list or dict goes on where the text was cut.
    pub(crate) unfinished: bool,
    pub(crate) dicts: u64,
    /// Dicts whose entries were read, the base for missing fields.
    pub(crate) read_dicts: u64,
    pub(crate) dict_len: Range<usize>,
    pub(crate) fields: Vec<Field>,
    /// Merged values once the keys turned out to be data.
    pub(crate) any: Option<Id>,
    /// Dicts that had this field.
    pub(crate) present: u64,
    /// The dict that had this field last.
    pub(super) serial: u64,
}

impl Shape {
    pub(super) fn new() -> Self {
        Self {
            count: 0,
            nulls: 0,
            bools: 0,
            ints: 0,
            int_range: Range::default(),
            big_ints: 0,
            floats: 0,
            float_range: Range::default(),
            nans: 0,
            strings: 0,
            longest: 0,
            tally: Tally::new(Level::Raw, KINDS),
            others: Vec::new(),
            lists: 0,
            list_len: Range::default(),
            item: None,
            unfinished: false,
            dicts: 0,
            read_dicts: 0,
            dict_len: Range::default(),
            fields: Vec::new(),
            any: None,
            present: 0,
            serial: 0,
        }
    }
}

impl Shapes {
    pub(crate) fn null(&mut self, id: Id) {
        self.change(id, |s| {
            s.count += 1;
            s.nulls += 1;
        });
    }

    pub(crate) fn bool(&mut self, id: Id) {
        self.change(id, |s| {
            s.count += 1;
            s.bools += 1;
        });
    }

    pub(crate) fn int(&mut self, id: Id, value: i64) {
        self.change(id, |s| {
            s.int_range.grow(s.ints == 0, value);
            s.count += 1;
            s.ints += 1;
        });
    }

    pub(crate) fn big_int(&mut self, id: Id) {
        self.change(id, |s| {
            s.count += 1;
            s.big_ints += 1;
        });
    }

    pub(crate) fn float(&mut self, id: Id, value: f64) {
        self.change(id, |s| {
            s.count += 1;
            if value.is_nan() {
                s.nans += 1;
            } else {
                s.float_range.grow(s.floats == 0, value);
                s.floats += 1;
            }
        });
    }

    pub(crate) fn text(&mut self, id: Id, value: &str) {
        self.sized_text(id, value, value.len());
    }

    /// A text given by its start and its full length.
    pub(crate) fn sized_text(&mut self, id: Id, start: &str, len: usize) {
        self.change(id, |s| {
            s.count += 1;
            s.strings += 1;
            s.longest = s.longest.max(len);
            s.tally.add(start);
        });
    }

    pub(crate) fn other(&mut self, id: Id, name: &'static str) {
        self.change(id, |s| {
            s.count += 1;
            if let Some(other) = s.others.iter_mut().find(|o| o.0 == name) {
                other.1 += 1;
            } else {
                s.others.push((name, 1));
            }
        });
    }

    pub(crate) fn list(&mut self, id: Id, len: usize) {
        self.change(id, |s| {
            s.list_len.grow(s.lists == 0, len);
            s.count += 1;
            s.lists += 1;
        });
    }

    /// Counts a dict whose length `close_dict` adds later.
    pub(crate) fn open_dict(&mut self, id: Id) {
        self.change(id, |s| {
            s.count += 1;
            s.dicts += 1;
            s.read_dicts += 1;
        });
    }

    pub(crate) fn close_dict(&mut self, id: Id, len: usize) {
        self.change(id, |s| {
            let first = s.dict_len.high == 0 && s.dict_len.low == 0;
            s.dict_len.grow(first, len);
        });
    }

    /// Counts a dict; `read` is whether its entries follow.
    pub(crate) fn dict(&mut self, id: Id, len: usize, read: bool) {
        self.change(id, |s| {
            s.dict_len.grow(s.dicts == 0, len);
            s.count += 1;
            s.dicts += 1;
            s.read_dicts += u64::from(read);
        });
    }
}
