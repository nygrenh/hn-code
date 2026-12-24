#![expect(
    unused_imports,
    reason = "convention prelude import; fixture uses no prelude types"
)]
use crate::prelude::*;

fn findings(source: &str) -> String {
    let parsed = ruff_python_parser::parse_module(source).expect("parse");
    crate::preflight::check(source, &parsed, 2)
}

#[test]
fn file_mistakes_name_the_replacement() {
    for (source, wanted) in [
        ("import os\nos.chdir('a')", "`cwd=`"),
        ("import glob", ".glob(pattern)"),
        ("from glob import glob", ".glob(pattern)"),
        ("import json, shutil", "tools.run_command"),
        ("import tempfile as t", "`SCRATCH`"),
        ("p.read_text(encoding='utf-8')", "no arguments"),
        ("p.read_text('utf-8')", "no arguments"),
        ("p.write_text(t, newline='')", "only the text"),
        ("p.write_text(t, 'utf-8')", "only the text"),
        ("p.touch()", "write_text(\"\")"),
        (
            "try: ...\nexcept UnicodeDecodeError as e:\n    print(e.reason)",
            "`str(error)`",
        ),
        ("open(p, 'x')", "exists()"),
        ("open(p, mode='xb')", "exists()"),
        ("sorted(open(p))", "splitlines()"),
        ("dict(zip(names, open(p)))", "splitlines()"),
        ("''.join(open(p))", "splitlines()"),
        (
            "with open(p) as f:\n    for n, line in enumerate(f, 1):\n        print(n, line)",
            "splitlines()",
        ),
    ] {
        let text = findings(source);
        assert!(text.contains(wanted), "{source}: {text}");
        assert_eq!(text.lines().count(), 1, "{source}: {text}");
    }
}

#[test]
fn working_file_code_is_left_alone() {
    for source in [
        "import html, os.path\nfrom pathlib import Path",
        "from .glob import x",
        "p.read_text()",
        "p.write_text(t)",
        "open(p, encoding='utf-8')",
        "open(p, 'w')",
        "open('x')",
        "open(p, mode)",
        "for line in open(p): ...",
        "sorted(open(p).readlines())",
        "sorted([line for line in open(p)])",
        // The first use loads the file.
        "with open(p) as f:\n    f.seek(0)\n    print(sorted(f))",
        "try: ...\nexcept UnicodeDecodeError as e:\n    print(e)\nprint(e.start)",
        "try: ...\nexcept ValueError as e:\n    print(e.start)",
        // The script's own functions of these names.
        "class A:\n    def touch(self): ...\nA().touch()",
        "class A:\n    def read_text(self, a): ...\nA().read_text(1)",
        "def open(p, mode): ...\nopen(p, 'x')",
    ] {
        assert_eq!(findings(source), "", "{source}");
    }
}
