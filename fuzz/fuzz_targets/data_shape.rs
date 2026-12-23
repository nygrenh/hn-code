#![no_main]

use arbitrary::{Arbitrary, Unstructured};
use data_shape::{Description, ErrorKind, Mode, Node, ValueRef, describe_text, describe_value};
use libfuzzer_sys::fuzz_target;

/// Cancellation checks before a run is stopped, so that cyclic values stay fast.
const CHECKS: u32 = 8;

#[derive(Arbitrary, Debug)]
enum Made {
    Null,
    Bool,
    Int(i64),
    BigInt,
    Float(f64),
    Text(String),
    /// Ids of other values, taken modulo their number, so values may hold themselves.
    List(Vec<u8>),
    Dict(Vec<(u8, u8)>),
}

#[derive(Clone, Copy)]
struct At<'v>(&'v [Made], usize);

impl<'v> At<'v> {
    fn go(self, id: u8) -> Self {
        Self(self.0, usize::from(id) % self.0.len())
    }
}

impl<'v> ValueRef<'v> for At<'v> {
    fn node(self) -> Node<'v> {
        match &self.0[self.1] {
            Made::Null => Node::Null,
            Made::Bool => Node::Bool,
            Made::Int(value) => Node::Int(*value),
            Made::BigInt => Node::BigInt,
            Made::Float(value) => Node::Float(*value),
            Made::Text(text) => Node::Str(text),
            Made::List(items) => Node::List(items.len()),
            Made::Dict(entries) => Node::Dict(entries.len()),
        }
    }

    fn item(self, index: usize) -> Option<Self> {
        let Made::List(items) = &self.0[self.1] else { return None };
        items.get(index).map(|id| self.go(*id))
    }

    fn entry(self, index: usize) -> Option<(Self, Self)> {
        let Made::Dict(entries) = &self.0[self.1] else { return None };
        entries.get(index).map(|(key, value)| (self.go(*key), self.go(*value)))
    }
}

fn check(mode: Mode, run: impl Fn(&mut dyn FnMut() -> bool) -> Result<Description, data_shape::Error>) {
    let stopped = || {
        let mut calls = 0;
        run(&mut || {
            calls += 1;
            calls > CHECKS
        })
    };
    match stopped() {
        Ok(shape) => {
            let text = shape.as_str();
            assert!(text.len() <= mode.max_bytes() && text.ends_with('\n'));
            assert!(!text.chars().any(|c| c.is_control() && c != '\n'));
            assert!(!text.lines().any(|line| line.starts_with("[kept")));
            assert_eq!(Some(shape), stopped().ok());
        }
        Err(error) => assert!(matches!(error.kind(), ErrorKind::Cancelled)),
    }
}

// Describes any text and any graph of values. Must never panic, overflow the stack, pass the size
// limit or let a control character through; equal input must give equal output.
fuzz_target!(|data: &[u8]| {
    let Some((kind, data)) = data.split_first() else { return };
    let mode = if kind & 1 == 0 { Mode::Full } else { Mode::Structure };
    if kind & 2 == 0 {
        let text = String::from_utf8_lossy(data);
        check(mode, |cancelled| describe_text(&text, mode, cancelled));
    } else if let Ok(values) = Vec::<Made>::arbitrary(&mut Unstructured::new(data))
        && !values.is_empty()
    {
        check(mode, |cancelled| describe_value(At(&values, 0), mode, cancelled));
    }
});
