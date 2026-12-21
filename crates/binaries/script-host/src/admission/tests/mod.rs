#![expect(
    unused_imports,
    reason = "convention prelude import; fixture uses no prelude types"
)]
use crate::prelude::*;

use frame_protocol::SourceRange;

use super::AwaitOperands;

fn range(source: &str, expression: &str) -> SourceRange {
    let start = source.find(expression).expect("expression") as u32;
    SourceRange {
        start,
        end: start + expression.len() as u32,
    }
}

#[test]
fn direct_await_is_local_to_the_operand() {
    let source = "async def f():\n    return await tools.write(path='x', content='y')\n";
    let operands = AwaitOperands::parse(source).expect("parse");
    assert!(operands.contains(range(source, "tools.write(path='x', content='y')")));
}

#[test]
fn nested_and_deferred_calls_are_not_direct_operands() {
    let source = "await [tools.write(path='x', content='y'), tools.read_file(path='a')][1]\n";
    let operands = AwaitOperands::parse(source).expect("parse");
    assert!(!operands.contains(range(source, "tools.write(path='x', content='y')")));
    assert!(!operands.contains(range(source, "tools.read_file(path='a')")));
}
