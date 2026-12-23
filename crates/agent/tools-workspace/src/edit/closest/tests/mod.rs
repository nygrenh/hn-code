#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use super::*;

const PATH: &str = "src/a.rs";

/// The explanation, checked for its bounds; empty when there is none.
fn explained(file: &str, old: &str) -> String {
    assert!(!file.contains(old), "{old:?} is there");
    let text = explain(PATH, file, old).unwrap_or_default();
    assert!(text.len() < 1024, "{} bytes: {text}", text.len());
    text
}

#[test]
fn details_that_differ_are_named_with_the_first_one() {
    for (file, old, details, first) in [
        (
            "a {\n\tlet x = 1;\n}\n",
            "a {\n    let x = 1;\n}",
            "line 1 with different whitespace\n",
            "the file has 1 newline, 1 tab where old has 1 newline, 4 spaces",
        ),
        (
            "x\n  let y = 1;\n",
            "    let y = 1;",
            "line 2 with different whitespace\n",
            "the file has 2 spaces where old has 4 spaces",
        ),
        (
            "let a = 1;\r\nlet b = 2;\r\n",
            "let a = 1;\nlet b = 2;",
            "line 1 with different whitespace\n",
            "the file has 1 carriage return, 1 newline where old has 1 newline",
        ),
        (
            "let a = 1;  \nlet b\n",
            "let a = 1;\n",
            "line 1 with different whitespace\n",
            "the file has 2 spaces, 1 newline where old has 1 newline",
        ),
        (
            "f(a,b)\n",
            "f(a, b)",
            "line 1 with different whitespace\n",
            "the file has no whitespace where old has 1 space",
        ),
        (
            "one\u{a0}two\n",
            "one two",
            "line 1 with different whitespace\n",
            "the file has 1 U+00A0 where old has 1 space",
        ),
        (
            "It\u{2019}s here\n",
            "It's here",
            "line 1 with different quotes\n",
            "the file has `It\u{2019}s here` (U+2019) where old has `It's here`",
        ),
        (
            "pages 1\u{2013}2\n",
            "pages 1-2",
            "line 1 with different dashes\n",
            "the file has `1\u{2013}2` (U+2013) where old has `1-2`",
        ),
        (
            "p(\"a\\n\")\n",
            "p(\\\"a\\\\n\\\")",
            "line 1 with different backslash escapes\n",
            "the file has `\"a\\n\")` where old has `\\\"a\\\\n\\\")`",
        ),
        (
            "one\ntwo\n",
            "one\\ntwo",
            "line 1 with different backslash escapes\n",
            "the file has 1 newline where old has no whitespace",
        ),
        (
            "say \u{201c}a  b\u{201d}\n",
            "say \"a b\"",
            "line 1 with different whitespace and quotes\n",
            "(U+201C) where old has",
        ),
    ] {
        let text = explained(file, old);
        let start = "old text was not found; src/a.rs has it at ";
        assert!(text.starts_with(&format!("{start}{details}")), "{text}");
        assert!(text.contains(first), "{old:?}: {text}");
    }
}

#[test]
fn a_second_place_is_named() {
    let text = explained("f(a,b)\nx\nf(a,b)\n", "f(a, b)");
    assert!(
        text.contains("line 1 with different whitespace, and again at line 3\n"),
        "{text}"
    );
}

#[test]
fn a_changed_text_is_found_and_shown_with_numbers() {
    let file = "fn a() {\n    let first = 1;\n    let count = 3;\n    call(first, count);\n}\n\nfn b() {}\n";
    let text = explained(
        file,
        "    let first = 1;\n    let count = 2;\n    call(first, count);",
    );
    assert_eq!(
        text,
        "old text was not found; the most similar text is near line 3 of src/a.rs\n\
         first difference: the file has `3;` where old has `2;`\n    \
             1 | fn a() {\n    \
             2 |     let first = 1;\n    \
             3 |     let count = 3;\n    \
             4 |     call(first, count);\n    \
             5 | }"
    );
    for (old, first) in [
        (
            "let coumt = 3;",
            "the file has `count = 3;` where old has `coumt = 3;`",
        ),
        (
            "    let first = 1;\n    let other = 9;\n    let count = 3;\n    call(first, count);",
            "old has the line `let other = 9;`, which the file does not have there",
        ),
        (
            "    let first = 1;\n    call(first, count);\n}",
            "old leaves out the line `let count = 3;`",
        ),
        // More at the start or inside does not move the place to another line.
        (
            "call(mut first, count);",
            "the file has `first, count);` where old has `mut first, count);`",
        ),
        // The text begins and ends inside a line.
        (
            "first = 1;\n    let count = 4;\n    call(first,",
            "the file has `3;` where old has `4;`",
        ),
        (
            "fn z() {\n    let first = 1;\n    let count = 3;",
            "the file has `a() {` where old has `z() {`",
        ),
    ] {
        let text = explained(file, old);
        assert!(text.contains(first), "{old}: {text}");
    }
}

#[test]
fn nothing_close_says_nothing() {
    let file = include_str!("../mod.rs");
    for old in [
        "missing",
        "\u{7}",
        "   \n",
        "class Animal:\n    def speak(self):\n        raise NotImplementedError",
        "SELECT name, price FROM products WHERE price > 10 ORDER BY name",
        include_str!("../../../registry/mod.rs"),
        include_str!("../../../run_command/shell/mod.rs"),
    ] {
        assert_eq!(explained(file, old), "", "{old}");
    }
    assert_eq!(explained("", "something"), "");
    assert_eq!(explained("ab", "something else"), "");
}

/// The largest file and text stay fast, and one endless line is cut around the difference.
#[test]
fn large_input_is_bounded() {
    let mut file: String = (0..90_000)
        .map(|n| format!("let value_{n} = compute({n});\n"))
        .collect();
    file.push_str("fn target() {\n\treturn special;\n}\n");
    let started = std::time::Instant::now();
    let text = explained(&file, "fn target() {\n    return special;\n}");
    assert!(
        text.contains("at line 90001 with different whitespace"),
        "{text}"
    );
    let text = explained(&file, "fn target() {\n    return specials;\n}");
    assert!(text.contains("near line 90002"), "{text}");
    explained(&file, &"let other_value = compute(\"é\");\n".repeat(30_000));
    let endless = file.replace('\n', " ");
    let text = explained(&endless, "return  special;");
    assert!(
        text.contains("...") && text.contains("return special;"),
        "{text}"
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
}

/// Whatever the texts are, the answer is bounded and names lines that exist.
#[test]
fn any_text_is_handled() {
    use proptest::prelude::*;
    let part = "[ab\\\\nu{}'\"\u{2019}\u{2014}é \t\r\n]{0,40}";
    proptest!(|(file in part, old in part)| {
        if !file.contains(&old)
            && let Some(text) = explain(PATH, &file, &old)
        {
            prop_assert!(text.len() < 1024);
            let shown = text.lines().filter(|line| line.contains(" | ")).count();
            prop_assert!(shown > 0, "{}", text);
        }
    });
}
