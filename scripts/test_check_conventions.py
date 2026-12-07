import unittest
from tempfile import TemporaryDirectory
from pathlib import Path

from scripts.check_conventions import fix_file, scan_source


class CheckConventionsTests(unittest.TestCase):
    def test_source_modules_require_the_prelude_import(self) -> None:
        diagnostics = scan_source("fn run() {}\n", Path("src/worker.rs"))
        self.assertEqual(len(diagnostics), 1)
        self.assertIn("use crate::prelude::*;", diagnostics[0].message)

    def test_inline_support_modules_are_reported(self) -> None:
        diagnostics = scan_source(
            "pub mod prelude { pub use crate::Error; }\n", Path("src/lib.rs")
        )
        self.assertEqual(len(diagnostics), 1)
        self.assertIn("external module file", diagnostics[0].message)

    def test_fix_is_idempotent_and_extracts_support_modules(self) -> None:
        with TemporaryDirectory() as directory:
            source_dir = Path(directory) / "src"
            source_dir.mkdir()
            root = source_dir / "lib.rs"
            root.write_text(
                "#![allow(dead_code)]\n//! docs\n\n"
                "pub mod prelude { pub use crate::Error; }\n"
                "pub mod re_exports {}\n",
                encoding="utf-8",
            )
            worker = source_dir / "worker.rs"
            worker.write_text("fn run() {}\n", encoding="utf-8")

            self.assertEqual(fix_file(root), [])
            self.assertEqual(fix_file(worker), [])
            first = {path.name: path.read_bytes() for path in source_dir.iterdir()}
            self.assertEqual(fix_file(root), [])
            self.assertEqual(fix_file(worker), [])
            self.assertEqual(first, {path.name: path.read_bytes() for path in source_dir.iterdir()})
            self.assertIn(b"pub mod prelude;", root.read_bytes())
            self.assertIn(b"use crate::prelude::*;", worker.read_bytes())

    def test_fix_places_prelude_after_multiline_inner_attributes(self) -> None:
        with TemporaryDirectory() as directory:
            worker = Path(directory) / "src" / "worker.rs"
            worker.parent.mkdir()
            worker.write_text(
                "#![expect(\n    unused_imports,\n    reason = \"selected by features\"\n)]\n"
                "fn run() {}\n",
                encoding="utf-8",
            )

            self.assertEqual(fix_file(worker), [])
            self.assertEqual(
                worker.read_text(encoding="utf-8"),
                "#![expect(\n    unused_imports,\n    reason = \"selected by features\"\n)]\n"
                "use crate::prelude::*;\nfn run() {}\n",
            )

    def test_fix_preserves_nested_prelude_imports(self) -> None:
        with TemporaryDirectory() as directory:
            worker = Path(directory) / "src" / "worker.rs"
            worker.parent.mkdir()
            worker.write_text(
                "mod nested { use crate::prelude::*; fn run() {} }\n",
                encoding="utf-8",
            )

            self.assertEqual(fix_file(worker), [])
            self.assertEqual(
                worker.read_text(encoding="utf-8"),
                "use crate::prelude::*;\n"
                "mod nested { use crate::prelude::*; fn run() {} }\n",
            )

    def test_fix_only_extracts_root_support_modules(self) -> None:
        with TemporaryDirectory() as directory:
            root = Path(directory) / "src" / "lib.rs"
            root.parent.mkdir()
            original = (
                "pub mod outer { pub mod prelude { pub use crate::Error; } }\n"
            )
            root.write_text(original, encoding="utf-8")

            self.assertEqual(fix_file(root), [])
            self.assertEqual(root.read_text(encoding="utf-8"), original)
            self.assertFalse((root.parent / "prelude.rs").exists())

    def test_fix_conflict_does_not_mutate_any_file(self) -> None:
        with TemporaryDirectory() as directory:
            source_dir = Path(directory) / "src"
            source_dir.mkdir()
            root = source_dir / "lib.rs"
            prelude = source_dir / "prelude.rs"
            root.write_text(
                "pub mod prelude { pub use crate::Error; }\n",
                encoding="utf-8",
            )
            prelude.write_text("existing\n", encoding="utf-8")

            diagnostics = fix_file(root)

            self.assertEqual(len(diagnostics), 1)
            self.assertEqual(root.read_text(encoding="utf-8"), "pub mod prelude { pub use crate::Error; }\n")
            self.assertEqual(prelude.read_text(encoding="utf-8"), "existing\n")

    def test_fix_deduplicates_only_root_prelude_imports(self) -> None:
        with TemporaryDirectory() as directory:
            worker = Path(directory) / "src" / "worker.rs"
            worker.parent.mkdir()
            worker.write_text(
                "use crate::prelude::*;\n"
                "mod nested { use crate::prelude::*; }\n"
                "use crate::prelude::*;\n"
                "fn run() {}\n",
                encoding="utf-8",
            )

            self.assertEqual(fix_file(worker), [])
            self.assertEqual(
                worker.read_text(encoding="utf-8"),
                "use crate::prelude::*;\n"
                "mod nested { use crate::prelude::*; }\n"
                "fn run() {}\n",
            )

    def test_direct_hn_code_error_constructor_is_reported(self) -> None:
        diagnostics = scan_source(
            """
            error_base::define_error!(Error, ErrorKind, crate_err { Invalid });
            fn make() -> Error {
                Error::new(ErrorKind::Invalid, "bad")
            }
            """,
            Path("src/lib.rs"),
        )
        self.assertEqual(len(diagnostics), 1)
        self.assertEqual((diagnostics[0].line, diagnostics[0].column), (4, 17))

    def test_qualified_local_constructor_is_reported(self) -> None:
        diagnostics = scan_source(
            """
            error_base::define_error!(Error, ErrorKind, crate_err { Invalid });
            fn make() -> Error {
                crate::Error::new_with_source(ErrorKind::Invalid, "bad", source)
            }
            """,
            Path("src/lib.rs"),
        )
        self.assertEqual(len(diagnostics), 1)

    def test_standard_library_error_is_ignored(self) -> None:
        diagnostics = scan_source(
            """
            error_base::define_error!(Error, ErrorKind, crate_err { Invalid });
            fn make() -> std::io::Error {
                std::io::Error::new(std::io::ErrorKind::Other, "bad")
            }
            """,
            Path("src/lib.rs"),
        )
        self.assertEqual(diagnostics, [])

    def test_comments_and_strings_are_ignored(self) -> None:
        diagnostics = scan_source(
            r'''
            error_base::define_error!(Error, ErrorKind, crate_err { Invalid });
            // Error::new(ErrorKind::Invalid, "comment")
            const EXAMPLE: &str = "Error::new(ErrorKind::Invalid, \\\"string\\\")";
            fn make() -> Error {
                crate_err!(Invalid, "bad")
            }
            ''',
            Path("src/lib.rs"),
        )
        self.assertEqual(diagnostics, [])

    def test_nested_expression_is_reported_and_macro_construction_is_not(self) -> None:
        diagnostics = scan_source(
            """
            error_base::define_error!(Error, ErrorKind, crate_err { Invalid });
            fn make() -> Result<(), Error> {
                let value = Some(Error::new_with_context(
                    ErrorKind::Invalid,
                    format!("{}", 1),
                    context,
                ));
                crate_err!(Invalid, "good");
                Ok(value.map(|_| ()))
            }
            """,
            Path("src/lib.rs"),
        )
        self.assertEqual(len(diagnostics), 1)

    def test_untyped_sqlx_functions_are_reported(self) -> None:
        diagnostics = scan_source(
            """
            fn load() {
                sqlx::query("SELECT 1");
                sqlx::query_as::<_, Row>("SELECT 1");
                sqlx::query_scalar("SELECT 1");
                sqlx::query_file!("query.sql");
                sqlx::query_file_as!(Row, "query.sql");
            }
            """,
            Path("src/lib.rs"),
        )
        self.assertEqual(len(diagnostics), 3)
        self.assertTrue(all("untyped SQLx query" in item.message for item in diagnostics))

    def test_sqlx_alias_is_reported_but_macros_are_not(self) -> None:
        diagnostics = scan_source(
            """
            use sqlx::query as raw_query;
            use sqlx::query_as;
            fn load() {
                raw_query("SELECT 1");
                query_as::<_, Row>("SELECT 1");
                sqlx::query!("SELECT 1");
                sqlx::query_scalar!("SELECT 1");
            }
            """,
            Path("src/lib.rs"),
        )
        self.assertEqual(len(diagnostics), 2)

    def test_sqlx_query_names_in_other_modules_are_ignored(self) -> None:
        diagnostics = scan_source(
            """
            fn load() {
                other::query("SELECT 1");
                std::io::Error::new(std::io::ErrorKind::Other, "bad");
            }
            """,
            Path("src/lib.rs"),
        )
        self.assertEqual(diagnostics, [])


    def global_state(self, source: str, path: str = "src/lib.rs") -> list[str]:
        return [d.message for d in scan_source(source, Path(path)) if "global mutable state" in d.message]

    def test_mutable_statics_are_reported(self) -> None:
        messages = self.global_state(
            """
            static mut COUNT: u32 = 0;
            pub static NEXT: std::sync::atomic::AtomicU64 = AtomicU64::new(0);
            static STATE: Mutex<Vec<u8>> = Mutex::new(Vec::new());
            static CACHE: LazyLock<RwLock<HashMap<u8, u8>>> = LazyLock::new(Default::default);
            static SLOT: OnceLock<Mutex<u8>> = OnceLock::new();
            fn hidden() { static CALLS: AtomicUsize = AtomicUsize::new(0); }
            thread_local! { static LOCAL: RefCell<u8> = RefCell::new(0); }
            """
        )
        self.assertEqual(len(messages), 7)
        self.assertIn("static mut COUNT", messages[0])
        self.assertIn("thread_local! LOCAL", messages[-1])

    def test_immutable_statics_are_allowed(self) -> None:
        self.assertEqual(
            self.global_state(
                """
                static MIGRATOR: Migrator = sqlx::migrate!("./migrations");
                static PATTERN: LazyLock<Regex> = LazyLock::new(|| Regex::new("x").unwrap());
                static NAMES: OnceLock<Vec<String>> = OnceLock::new();
                const LIMIT: usize = 4;
                thread_local! { static ID: u64 = 7; }
                """
            ),
            [],
        )

    def test_test_code_and_binaries_may_keep_global_state(self) -> None:
        source = "static NEXT: AtomicU64 = AtomicU64::new(0);\n"
        for path in ("src/tests/mod.rs", "tests/support.rs", "benches/b.rs", "src/main.rs", "src/bin/tool.rs"):
            self.assertEqual(self.global_state(source, path), [], path)
        self.assertEqual(
            self.global_state(
                """
                #[cfg(test)]
                mod tests { static NEXT: AtomicU64 = AtomicU64::new(0); }
                #[cfg(all(test, unix))]
                #[allow(dead_code)]
                static HOOK: AtomicBool = AtomicBool::new(false);
                """
            ),
            [],
        )
        self.assertEqual(self.global_state("#![cfg(test)]\n" + source), [])
        self.assertEqual(
            len(self.global_state("#[cfg(not(test))]\n" + source)), 1
        )

    def test_binary_only_crate_modules_are_exempt(self) -> None:
        with TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "bin" / "src" / "state").mkdir(parents=True)
            (root / "bin" / "src" / "main.rs").write_text("", encoding="utf-8")
            (root / "lib" / "src" / "state").mkdir(parents=True)
            (root / "lib" / "src" / "lib.rs").write_text("", encoding="utf-8")
            source = "use crate::prelude::*;\nstatic NEXT: AtomicU64 = AtomicU64::new(0);\n"
            self.assertEqual(scan_source(source, Path("bin/src/state/mod.rs"), repository_root=root), [])
            self.assertEqual(len(scan_source(source, Path("lib/src/state/mod.rs"), repository_root=root)), 1)


if __name__ == "__main__":
    unittest.main()
