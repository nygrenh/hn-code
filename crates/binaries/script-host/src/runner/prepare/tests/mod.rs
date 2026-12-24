#![expect(
    unused_imports,
    reason = "convention prelude import; fixture uses no prelude types"
)]
use crate::prelude::*;

use super::*;

const TOOLS: &str = "from typing import TypedDict
class _a(TypedDict):
    text: str
class _b(TypedDict):
    total: int
class _Tools:
    async def a(self, *, n: int = ...) -> _a: ...
    async def b(self) -> _b: ...
tools: _Tools
";

/// The findings of a script that imports asyncio on its first line; empty when it passes.
fn findings(code: &str) -> String {
    let catalog = Catalog {
        names: vec!["a".to_owned(), "b".to_owned()],
        stubs: TOOLS.to_owned(),
    };
    match prepare(&format!("import asyncio\n{code}"), &catalog, None) {
        Ok(_) => String::new(),
        Err(error) => {
            assert_eq!(error.kind(), ErrorKind::Check, "{error}");
            error.to_string()
        }
    }
}

#[test]
fn gather_types_each_call_by_itself() {
    for code in [
        "x, y = await asyncio.gather(tools.a(), tools.b())\nprint(x['text'] + '', y['total'] + 1)",
        "r = await asyncio.gather(tools.a(), tools.b())\nprint(r[0]['text'], r[1]['total'], len(r), r[:1])",
        "r = await asyncio.gather(tools.a(), tools.b(), tools.a())\nfor x in r:\n    print(x)\nx, *rest = r",
        "async def f(n: int) -> str:\n    return str(n)\nx, y = await asyncio.gather(f(1), tools.b())\nprint(x.upper(), y['total'])",
        "g = asyncio.gather(tools.a(), tools.b())\nx, y = await g\nprint(y['total'])",
        "x, y = await asyncio.gather(asyncio.gather(tools.a(), tools.b()), tools.b())\nprint(x[1]['total'], y['total'])",
        "x, y = asyncio.run(asyncio.gather(tools.a(), tools.b()))\nprint(y['total'])",
        "v = await asyncio.gather(tools.a(), tools.a(), tools.a(), tools.a(), tools.a(), tools.a(), tools.a(), tools.b())\nprint(v[7]['total'])",
    ] {
        assert_eq!(findings(code), "", "{code}");
    }
}

/// The star form is a list, alone and after plain calls, and longer than any overload.
#[test]
fn a_starred_gather_is_a_list() {
    let nine = ["tools.a()"; 9].join(", ");
    for code in [
        "r = await asyncio.gather(*[tools.a(n=n) for n in range(3)])\nr.append({'text': ''})\nprint(r[5]['text'])".to_owned(),
        "calls = [tools.a(), tools.a()]\nr: list = await asyncio.gather(*calls)\nprint(r[1]['text'])".to_owned(),
        "r: list = await asyncio.gather(tools.a(), *[tools.a() for _ in range(3)])\nprint(r[3]['text'])".to_owned(),
        format!("r: list = await asyncio.gather({nine})\nprint(r[8]['text'])"),
    ] {
        assert_eq!(findings(&code), "", "{code}");
    }
}

#[test]
fn wrong_uses_of_gather_are_still_reported() {
    for code in [
        "x, y = await asyncio.gather(tools.a(), tools.b()); print(x['total'])",
        "x, y = await asyncio.gather(tools.a(), tools.b()); print(y['text'])",
        "x, y, z = await asyncio.gather(tools.a(), tools.b())",
        "r = await asyncio.gather(tools.a(), tools.b()); print(r[2])",
        "r = await asyncio.gather(*[tools.a() for _ in range(3)]); print(r[0]['total'])",
        "await asyncio.gather(tools.a(), 5)",
        "await asyncio.gather([tools.a(), tools.b()])",
        "asyncio.gather(tools.a(), tools.b())[0]",
        "asyncio.nothing()",
    ] {
        let text = findings(code);
        assert!(text.starts_with("script.py:2:"), "{code}: {text}");
    }
}

/// Fails when Monty changes its stub, so that this copy follows.
#[test]
fn the_asyncio_stub_differs_from_monty_only_in_gather() {
    let theirs = monty_typeshed::file_system()
        .read_to_string("stdlib/asyncio.pyi")
        .expect("Monty's stub");
    let (before, rest) = ASYNCIO
        .source_code
        .split_once("# begin gather overloads\n")
        .expect("start");
    let (_, after) = rest.split_once("# end gather overloads\n").expect("end");
    let gather = "def gather(*awaitables: _FutureLike[_T]) -> _Future[list[_T]]: ...\n";
    assert_eq!(theirs, format!("{before}{gather}{after}"));
}
