//! The Python part of `shape`, which refuses a value before the interpreter copies it.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

/// The host function behind `shape`. Without an argument it returns two numbers of bytes: what a
/// copy may take, and what the script itself may still take.
pub(crate) const HOST: &str = "_shape";

/// Defines `shape` in lines of their own, run before the script's first line.
///
/// The interpreter copies arguments before host code sees them, and a copy over the process limit
/// ends the helper. So this adds up an upper bound of the copy first. Per item the numbers cover a
/// 72 byte node, its share of a doubling list and of the copier's own tables. `spare` covers this
/// function's own set and list. A script cannot change the builtins this uses, as they are bound
/// here. Ids share their low bits and integers hash to themselves, so `mark` spreads them (the
/// divisor is prime) to keep the set fast.
const GUARD: &str = r#"def _guard(ask, words, plain, pairs, groups, is_a, size, name, attrs, fail):
    def shape(value, /):
        room, spare = ask()
        seen, todo = set(), [[value]]
        while todo and room >= 0:
            group = todo.pop()
            keys = is_a(group, pairs)
            if not keys:
                room -= 180 * size(group)
                if room < 0:
                    break
            for item in group:
                if keys:
                    mark = name(item) * 134217757 % 34359738337
                    if mark in seen:
                        room -= 12
                        continue
                    seen.add(mark)
                    room -= 192
                    spare -= 100
                if is_a(item, plain):
                    continue
                if is_a(item, words):
                    room -= 70 + size(item) * (1 if item.isascii() else 4)
                    continue
                mark = name(item) * 134217757 % 34359738337
                if keys or mark not in seen:
                    seen.add(mark)
                    room -= 70
                    spare -= 260
                    if spare < 0:
                        room = -1
                        break
                    if is_a(item, groups):
                        todo.append(item)
                        if is_a(item, pairs):
                            todo.append(item.values())
                    else:
                        todo.append(attrs(item, "__dict__", {}))
        seen = todo = group = item = None
        if room < 0:
            raise fail("the value is too large for shape(); pass the text it came from, or a slice of it")
        return ask(value)
    return shape
from collections import deque as _deque
shape = _guard(_shape, (str, bytes, bytearray), (int, float, type(None)), dict, (dict, list, tuple, set, frozenset, _deque), isinstance, len, id, getattr, ValueError)
del _guard, _shape, _deque
"#;

/// Returns the lines to run before `source`; empty unless it mentions `shape`.
pub(crate) fn lead(source: &str) -> &'static str {
    if source.contains("shape") { GUARD } else { "" }
}
