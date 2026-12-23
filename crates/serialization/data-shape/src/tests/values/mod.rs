//! Structured values: cycles, width, depth and sampling, without building them.
use crate::prelude::*;
use crate::{budget::Limits, describe::value_within, tests::small, value::order::Order};

/// Values made up on the fly, so that huge ones cost nothing.
#[derive(Clone, Copy, Debug)]
enum Made {
    /// A list that holds itself this many times.
    Cycle(usize),
    /// A dict that holds itself under this many keys.
    DictCycle(usize),
    /// Records with one text among the numbers, at this item.
    Records(usize, usize),
    Record(bool),
    /// Different keys with small dicts.
    Map(usize),
    /// Texts with one null at the second number.
    Texts(usize, usize),
    Key(&'static str),
    Null,
    Int(i64),
}

const NAMES: [&str; 6] = ["a", "b", "c", "d", "e", "f"];

impl ValueRef<'static> for Made {
    fn node(self) -> Node<'static> {
        match self {
            Self::Cycle(len) | Self::Records(len, _) | Self::Texts(len, _) => Node::List(len),
            Self::DictCycle(len) | Self::Map(len) => Node::Dict(len),
            Self::Record(_) => Node::Dict(2),
            Self::Key(key) => Node::Str(key),
            Self::Null => Node::Null,
            Self::Int(value) => Node::Int(value),
        }
    }

    fn item(self, index: usize) -> Option<Self> {
        match self {
            Self::Cycle(_) => Some(self),
            Self::Records(_, odd) => Some(Self::Record(index == odd)),
            Self::Texts(_, odd) if index == odd => Some(Self::Null),
            Self::Texts(..) => Some(Self::Key("ready 5ms")),
            _ => None,
        }
    }

    fn entry(self, index: usize) -> Option<(Self, Self)> {
        match (self, index) {
            (Self::DictCycle(_), _) => Some((Self::Key(NAMES[index % NAMES.len()]), self)),
            (Self::Map(_), _) => Some((Self::Int(0), Self::Record(false))),
            (Self::Record(_), 0) => Some((Self::Key("id"), Self::Int(1))),
            (Self::Record(true), _) => Some((Self::Key("size"), Self::Key("12"))),
            (Self::Record(false), _) => Some((Self::Key("size"), Self::Int(12))),
            _ => None,
        }
    }
}

fn describe(value: Made, limits: Limits) -> Description {
    value_within(value, Mode::Full, limits, &mut || false).unwrap()
}

#[test]
fn cycles_and_wide_values_end_within_the_limits() {
    let limits = small();
    for value in [
        Made::Cycle(1),
        Made::Cycle(2),
        Made::Cycle(1_000_000),
        Made::DictCycle(1),
        Made::DictCycle(6),
        Made::DictCycle(60),
        Made::DictCycle(1_000_000),
        Made::Records(1_000_000, 3),
        Made::Map(1_000_000),
        Made::Texts(1_000_000, 3),
    ] {
        let shape = describe(value, limits);
        let work = shape.work();
        let most = 2 * (limits.values + limits.count_values + limits.search_values);
        assert!(work.values_visited <= most, "{value:?}: {work:?}");
        assert!(work.entries_held < 3_000, "{value:?}: {work:?}");
        assert!(shape.as_str().len() <= Mode::Full.max_bytes(), "{value:?}");
    }
}

#[test]
fn values_within_the_limit_are_read_whole() {
    let shape = describe(Made::Records(1_000, 700), Limits::default());
    assert!(!shape.is_sampled());
    assert_eq!(
        shape.as_str(),
        "value: list of 1000\n  [item]: dict\n    id: int 1\n    size: 999x int 12 | 1x str \"12\"\n"
    );
}

#[test]
fn sampled_values_say_so_and_still_find_odd_records() {
    let limits = Limits {
        search_values: 60_000,
        ..small()
    };
    let shape = describe(Made::Records(9_000, 7_001), limits);
    let text = shape.as_str();
    assert!(shape.is_sampled());
    assert!(
        text.starts_with("sampled: 2000 of more than 4000 values; "),
        "{text}"
    );
    assert!(text.contains("list of 9000\n"), "{text}");
    assert!(text.contains("| 1+x str \"12\""), "{text}");
}

#[test]
fn sampled_text_lists_find_the_item_that_is_no_text() {
    let shape = describe(
        Made::Texts(20_000, 15_001),
        Limits {
            search_units: 4 << 20,
            ..small()
        },
    );
    assert!(
        shape.as_str().contains("items that are not text: None"),
        "{shape}"
    );
    assert!(shape.as_str().contains("+x ready #ms"), "{shape}");
}

#[test]
fn orders_visit_every_entry_once_and_know_what_is_left() {
    for len in [0, 1, 2, 63, 64, 65, 200, 1_000] {
        for stop in [0, 1, len / 3, len] {
            let mut order = Order::spread(len);
            let mut read: Vec<usize> = (0..stop.min(len)).filter_map(|_| order.next()).collect();
            read.sort_unstable();
            let taken: Vec<usize> = order.taken().collect();
            assert_eq!(read, taken, "{len} {stop}");
            let mut all: Vec<usize> = taken.into_iter().chain(order.rest()).collect();
            all.sort_unstable();
            assert_eq!(all, (0..len).collect::<Vec<_>>(), "{len} {stop}");
        }
    }
}

#[test]
fn cancelling_a_walk_is_an_error() {
    let mut asked = 0;
    let result = value_within(Made::Cycle(2), Mode::Full, Limits::default(), &mut || {
        asked += 1;
        asked == 3
    });
    assert!(matches!(result.unwrap_err().kind(), ErrorKind::Cancelled));
    assert_eq!(asked, 3);
}
