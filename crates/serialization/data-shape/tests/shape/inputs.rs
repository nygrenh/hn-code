//! Small made-up inputs in the form of real command output.

use std::fmt::Write;

/// A repeatable stream of numbers.
pub struct Numbers(pub u64);

impl Numbers {
    pub fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }

    pub fn pick<'t>(&mut self, texts: &[&'t str]) -> &'t str {
        texts[usize::try_from(self.below(texts.len() as u64)).unwrap()]
    }
}

fn lines(count: u64, mut line: impl FnMut(u64, &mut Numbers) -> String) -> String {
    let mut numbers = Numbers(0x5eed);
    (0..count).fold(String::new(), |mut out, at| {
        writeln!(out, "{}", line(at, &mut numbers)).unwrap();
        out
    })
}

pub fn json_lines() -> String {
    lines(120, |at, n| match at {
        70 => r#"{"id": 70, "project": "kiln", "minutes": "95"}"#.to_owned(),
        81 => r#"{"id": 81, "project": "kiln", "minutes": null}"#.to_owned(),
        90 => r#"{"id": 90, "project": "mill"}"#.to_owned(),
        119 => "-- 119 rows written --".to_owned(),
        _ => format!(
            r#"{{"id": {at}, "project": "{}", "minutes": {}}}"#,
            n.pick(&["kiln", "mill", "forge"]),
            n.below(300)
        ),
    })
}

pub fn units() -> String {
    lines(200, |at, n| {
        let slow = if at % 40 == 39 {
            format!("{}.{}s", n.below(9) + 1, n.below(10))
        } else {
            format!("{}ms", n.below(900))
        };
        format!(
            "GET /item/{at} took {slow} status={}",
            n.pick(&["200", "304"])
        )
    })
}

pub fn csv() -> String {
    let rows = lines(150, |at, n| {
        let day = format!("2031-02-{:02}", at % 28 + 1);
        let place = n.pick(&["north", "south", "west"]);
        match at {
            60 => format!("{day},{place},\"1,204.50\",ok"),
            99 => format!("n/a,{place},{}.{:02},ok", n.below(500), n.below(100)),
            120 => format!("{day},{place}"),
            _ => format!(
                "{day},{place},{}.{:02},{}",
                n.below(500),
                n.below(100),
                n.pick(&["ok", "", "late fee"])
            ),
        }
    });
    format!("date,region,amount,note\n{rows}")
}

/// Test output whose long backtrace must not hide the results.
pub fn test_run() -> String {
    let mut out = lines(14, |at, n| {
        format!("   Compiling part-{at} v0.{}.{}", n.below(9), n.below(20))
    });
    out.push_str("\nrunning 41 tests\n");
    let areas = ["parse", "store", "net::retry", "ui"];
    out.push_str(&lines(41, |at, n| {
        let state = if at == 17 { "FAILED" } else { "ok" };
        format!(
            "test {}::tests::case_{}_holds ... {state}",
            n.pick(&areas),
            n.pick(&["a", "bb", "c_d"])
        )
    }));
    out.push_str("\nthread 'store::tests::case_bb_holds' panicked at src/store.rs:88:9:\n");
    out.push_str("assertion failed: found.is_some()\nstack backtrace:\n");
    out.push_str(&lines(120, |at, n| {
        let name = n.pick(&[
            "core::ops::call",
            "<alloc::Boxed<F> as Fn>::call",
            "std::rt[4]::run",
            "main",
        ]);
        if at % 2 == 0 {
            format!("  {}: 0x{:x} - {name}", at / 2, n.below(1 << 40))
        } else {
            format!(
                "             at /build/{}/src/lib.rs:{}",
                n.pick(&["one", "two"]),
                n.below(900)
            )
        }
    }));
    out.push_str("error: test failed, to rerun pass `--lib`\n");
    out
}

pub fn commit_log() -> String {
    let words = [
        "Fix", "the", "slow", "parser;", "add", "a", "test", "(again)", "for", "it",
    ];
    lines(30, |_, n| {
        let subject: Vec<&str> = (0..4 + n.below(7)).map(|_| n.pick(&words)).collect();
        format!(
            "commit {:020x}{:020x}\nAuthor: Sample Person <sample@example.org>\nDate:   Mon Feb {} 10:{:02}:00 2031 +0000\n\n    {}\n",
            n.below(u64::MAX),
            n.below(u64::MAX),
            n.below(28) + 1,
            n.below(60),
            subject.join(" ")
        )
    })
}

/// One odd value in a column with many different ones.
pub fn hidden_value() -> String {
    lines(400, |at, n| {
        let owner = if at == 311 {
            "4417".to_owned()
        } else {
            format!(
                "{}{}",
                n.pick(&["ka", "mo", "ri"]),
                n.pick(&["la", "tu", "ne", "so", "mi", "ro", "ve"])
            )
        };
        format!("task {at} owner {owner} done")
    })
}

pub fn environment() -> String {
    "SHELL=/bin/sh\nAPI_KEY=sk-abcdef0123456789abcdef0123\nPASSWORD=hunter2\nHOME=/home/u\n"
        .to_owned()
}

pub fn nested_json() -> String {
    let items: Vec<String> = (0..40)
        .map(|at| {
            let extra = if at == 33 { r#", "yanked": true"# } else { "" };
            format!(r#"{{"name": "crate-{at}", "size": {}, "tags": ["x", "y"], "links": {{"home": null}}{extra}}}"#, at * 7)
        })
        .collect();
    format!(
        r#"{{"version": 3, "items": [{}], "next": null}}"#,
        items.join(", ")
    )
}
