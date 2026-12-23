use crate::prelude::*;

use super::CallSites;

const WRITE: &str = "tools.write(path='x', content='y')";

/// Finds the site of the only `WRITE` in `template`, where `W` stands for it.
fn site(template: &str) -> CallSite {
    let source = template.replace('W', WRITE);
    let parsed = ruff_python_parser::parse_module(&source).expect("parse");
    let start = source.find(WRITE).expect("write call");
    CallSites::find(&source, &parsed).get(SourceRange {
        start: start as u32,
        end: (start + WRITE.len()) as u32,
    })
}

#[test]
fn direct_operands_are_awaited() {
    for source in [
        "await W",
        "x = (await (W))['text']",
        "async def f():\n    return await W\n",
        "é = 'ü'\nawait W",
        "for p in 'ab':\n    try:\n        await W\n    except RuntimeError:\n        pass",
    ] {
        assert_eq!(site(source), CallSite::Awaited, "{source}");
    }
}

#[test]
fn direct_gather_arguments_are_gathered() {
    for (source, expected) in [
        ("import asyncio\nawait asyncio.gather(W)", false),
        (
            "import asyncio\nawait asyncio.gather(tools.read_file(path='a'), W)",
            false,
        ),
        ("from asyncio import gather\nawait gather(W)", false),
        ("import asyncio\nawait asyncio.gather(*[W, W2])", false),
        (
            "import asyncio\nawait asyncio.gather(*[W for p in ps])",
            true,
        ),
        (
            "import asyncio\nawait asyncio.gather(*[W for p in ps if p])",
            true,
        ),
        (
            "import asyncio\ntry:\n    await asyncio.gather(W)\nexcept RuntimeError:\n    pass",
            false,
        ),
        // Runs once, so a caught error cannot leave calls of an earlier run behind.
        (
            "import asyncio\ntry:\n    await asyncio.gather(*[W for p in ps])\nexcept RuntimeError:\n    pass",
            true,
        ),
        (
            "import asyncio\nasync def main():\n    try:\n        await asyncio.gather(*[W for p in ps])\n    except RuntimeError:\n        pass\nawait main()",
            true,
        ),
        (
            "import asyncio\nfor b in bs:\n    await asyncio.gather(*[W for p in b])",
            true,
        ),
    ] {
        let site = site(&source.replace("W2", "tools.read_file(path='a')"));
        assert!(
            matches!(site, CallSite::Gathered { repeats, .. } if repeats == expected),
            "{source}: {site:?}"
        );
    }
}

#[test]
fn gather_range_is_the_whole_await() {
    let CallSite::Gathered { await_range, .. } =
        site("import asyncio\nx = await asyncio.gather(W)")
    else {
        panic!("gathered");
    };
    assert_eq!(await_range.start, 19);
    assert_eq!(
        await_range.end as usize,
        19 + "await asyncio.gather()".len() + WRITE.len()
    );
}

#[test]
fn every_other_use_is_unproven() {
    for source in [
        "W",
        "t = W\nawait t",
        "await [W, tools.read_file(path='a')][1]",
        "await (W, tools.read_file(path='a'))[1]",
        "await (W if flag else tools.read_file(path='a'))",
        "await (x := W)",
        "await (lambda: W)()",
        "await f(W)",
        "await tools.write(path=W, content='z')",
        "await (tools.read_file(path='a') or W)",
        "import asyncio\nawait asyncio.gather([W, tools.read_file(path='a')][1])",
        "import asyncio\nawait asyncio.gather(W if flag else tools.read_file(path='a'))",
        "import asyncio\nawait asyncio.gather((x := W))",
        "import asyncio\nawait asyncio.gather((lambda: W)())",
        "import asyncio\nawait asyncio.gather(f(W))",
        "import asyncio\nawait asyncio.gather(*(W, tools.read_file(path='a')))",
        "import asyncio\nawait asyncio.gather(*(W for p in ps))",
        "import asyncio\nawait asyncio.gather(*[W for p in ps][1:])",
        "import asyncio\nawait asyncio.gather(*[[W] for p in ps])",
        "import asyncio\nawait asyncio.gather(*[tools.read_file(path='a') for p in ps if W])",
        "import asyncio\nawait asyncio.gather(*[tools.read_file(path='a') for p in [W]])",
        "import asyncio\nawait asyncio.gather(*[*[W]])",
        "import asyncio\nawait asyncio.gather(asyncio.gather(W))",
        "import asyncio\nawait asyncio.gather(tools.read_file(path='a'), return_exceptions=W)",
        "import asyncio\nawait asyncio.gather(W, return_exceptions=True)",
        "import asyncio\ng = asyncio.gather(W)\nawait g",
        "import asyncio\nasyncio.gather(W)",
        "import asyncio\nawait asyncio.wait([W])",
        "import asyncio\nawait asyncio.create_task(W)",
        "import asyncio\nawait asyncio.gather(*[W for p in ps])[0]",
    ] {
        assert_eq!(site(source), CallSite::Unproven, "{source}");
    }
}

#[test]
fn a_gather_that_may_be_rebound_proves_nothing() {
    for source in [
        "await asyncio.gather(W)",
        "await gather(W)",
        "asyncio = fake\nawait asyncio.gather(W)",
        "import asyncio\nasyncio = fake\nawait asyncio.gather(W)",
        "import fake as asyncio\nawait asyncio.gather(W)",
        "import asyncio\nimport fake as asyncio\nawait asyncio.gather(W)",
        "import asyncio\nfrom fake import asyncio\nawait asyncio.gather(W)",
        "import asyncio\nasync def f(asyncio):\n    await asyncio.gather(W)",
        "import asyncio\nfor asyncio in fakes:\n    await asyncio.gather(W)",
        "import asyncio\n(asyncio := fake)\nawait asyncio.gather(W)",
        "import asyncio\nwith fake as asyncio:\n    await asyncio.gather(W)",
        "import asyncio\ntry:\n    pass\nexcept E as asyncio:\n    await asyncio.gather(W)",
        "import asyncio\nclass asyncio:\n    pass\nawait asyncio.gather(W)",
        "import asyncio\ndef asyncio():\n    pass\nawait asyncio.gather(W)",
        "import asyncio\nasync def f():\n    global asyncio\n    await asyncio.gather(W)",
        "import asyncio\nmatch x:\n    case asyncio:\n        await asyncio.gather(W)",
        "import asyncio\ndel asyncio\nawait asyncio.gather(W)",
        "import asyncio\n\u{ff41}syncio = fake\nawait asyncio.gather(W)",
        "import asyncio\nexec('asyncio = fake')\nawait asyncio.gather(W)",
        "import asyncio\nglobals()['asyncio'] = fake\nawait asyncio.gather(W)",
        "from asyncio import gather\ngather = fake\nawait gather(W)",
        "from asyncio import wait as gather\nawait gather(W)",
        "from fake import gather\nawait gather(W)",
        "from asyncio import gather\nfrom fake import gather\nawait gather(W)",
        "from asyncio import gather\nasync def f(gather):\n    await gather(W)",
        "from asyncio import gather\ndef gather(*a):\n    return a[0]\nawait gather(W)",
        "from .asyncio import gather\nawait gather(W)",
    ] {
        assert_eq!(site(source), CallSite::Unproven, "{source}");
    }
}

#[test]
fn a_rebound_tools_name_proves_nothing() {
    for source in [
        "tools = fake\nawait W",
        "async def f(tools):\n    await W",
        "for tools in fakes:\n    await W",
        "exec('tools = fake')\nawait W",
    ] {
        assert_eq!(site(source), CallSite::Unproven, "{source}");
    }
}

#[test]
fn a_comprehension_that_may_be_abandoned_and_rerun_proves_nothing() {
    for source in [
        "import asyncio\nfor b in bs:\n    try:\n        await asyncio.gather(*[W for p in b])\n    except KeyError:\n        pass",
        "import asyncio\nasync def f(b):\n    await asyncio.gather(*[W for p in b])\nfor b in bs:\n    try:\n        await f(b)\n    except KeyError:\n        pass",
        "import asyncio\nasync def f(b):\n    await asyncio.gather(*[W for p in b])\ntry:\n    await f(1)\nexcept KeyError:\n    await f(2)",
        "import asyncio\nasync def f(b):\n    await asyncio.gather(*[W for p in b])\nt = asyncio.create_task(f(1))\nawait f(2)",
        "import asyncio\nasync def f(b):\n    await asyncio.gather(*[W for p in b])\nwith s:\n    await f(1)\nawait f(2)",
    ] {
        assert_eq!(site(source), CallSite::Unproven, "{source}");
    }
}
