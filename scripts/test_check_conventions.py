import unittest
import sys
from tempfile import TemporaryDirectory
from pathlib import Path

if str(Path(__file__).resolve().parent) not in sys.path:
    # The checker imports its bundled helper as a top-level module.
    sys.path.insert(0, str(Path(__file__).resolve().parent))
if __package__ in {None, ""}:  # Running this file directly from the repository root.
    sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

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

    def test_widget_expect_is_allowed_only_in_ui_with_reason(self) -> None:
        source = 'use crate::prelude::*;\n#[expect(clippy::disallowed_methods, reason = "component constructor") ]\nfn render() {}\n'
        self.assertEqual(
            scan_source(source, Path("crates/binaries/gui/src/ui/action.rs")),
            [],
        )
        diagnostics = scan_source(
            source, Path("crates/binaries/gui/src/settings/view.rs")
        )
        self.assertEqual(len(diagnostics), 1)
        self.assertIn("only under", diagnostics[0].message)

    def test_widget_expect_without_reason_is_rejected(self) -> None:
        diagnostics = scan_source(
            "use crate::prelude::*;\n#[expect(clippy::disallowed_types)]\nstruct Raw;\n",
            Path("crates/binaries/gui/src/ui/action.rs"),
        )
        self.assertEqual(len(diagnostics), 1)
        self.assertIn("non-empty reason", diagnostics[0].message)

    def test_widget_allow_cannot_bypass_scoped_expect_rule(self) -> None:
        for lint in ("disallowed_methods", "disallowed_types", "all"):
            with self.subTest(lint=lint):
                diagnostics = scan_source(
                    f"use crate::prelude::*;\n#[allow(clippy::{lint})]\nfn render() {{}}\n",
                    Path("crates/binaries/gui/src/ui/action.rs"),
                )
                self.assertEqual(len(diagnostics), 1)
                self.assertIn("may not be suppressed with #[allow]", diagnostics[0].message)

    def test_warnings_allow_cannot_bypass_scoped_expect_rule(self) -> None:
        diagnostics = scan_source(
            "use crate::prelude::*;\n#[allow(warnings)]\nfn render() {}\n",
            Path("crates/binaries/gui/src/ui/action.rs"),
        )
        self.assertEqual(len(diagnostics), 1)
        self.assertIn("broad lint-group allow", diagnostics[0].message)

    def test_broad_clippy_expect_is_rejected(self) -> None:
        diagnostics = scan_source(
            "use crate::prelude::*;\n#[expect(clippy::all, reason = \"everything\")]\nfn render() {}\n",
            Path("crates/binaries/gui/src/ui/action.rs"),
        )
        self.assertEqual(len(diagnostics), 1)
        self.assertIn("expect only disallowed_methods", diagnostics[0].message)

    def test_style_group_allow_is_rejected_inside_and_outside_ui(self) -> None:
        source = "use crate::prelude::*;\n#[allow(clippy::style)]\nfn render() {}\n"
        for path in (
            Path("crates/binaries/gui/src/ui/action.rs"),
            Path("crates/binaries/gui/src/settings/view.rs"),
        ):
            with self.subTest(path=path):
                diagnostics = scan_source(source, path)
                self.assertEqual(len(diagnostics), 1)
                self.assertIn("may not be suppressed with #[allow]", diagnostics[0].message)

    def test_style_group_expect_is_rejected_inside_and_outside_ui(self) -> None:
        source = (
            "use crate::prelude::*;\n"
            "#[expect(clippy::style, reason = \"broad style lint\")]\n"
            "fn render() {}\n"
        )
        for path in (
            Path("crates/binaries/gui/src/ui/action.rs"),
            Path("crates/binaries/gui/src/settings/view.rs"),
        ):
            with self.subTest(path=path):
                diagnostics = scan_source(source, path)
                self.assertEqual(len(diagnostics), 1)
                self.assertIn("broad Clippy #[expect] is forbidden", diagnostics[0].message)

    def test_nested_ui_module_does_not_grant_expect_scope(self) -> None:
        diagnostics = scan_source(
            "use crate::prelude::*;\nmod ui { #[expect(clippy::disallowed_types, reason = \"raw widget\")] struct Raw; }\n",
            Path("crates/binaries/gui/src/settings/view.rs"),
        )
        self.assertEqual(len(diagnostics), 1)
        self.assertIn("only under", diagnostics[0].message)

    def test_inner_widget_expect_outside_ui_is_rejected(self) -> None:
        diagnostics = scan_source(
            "#![expect(clippy::disallowed_methods, reason = \"raw widget\")]\nfn render() {}\n",
            Path("crates/binaries/gui/src/lib.rs"),
        )
        self.assertEqual(len(diagnostics), 1)
        self.assertIn("only under", diagnostics[0].message)

    def test_numeric_padding_and_spacing_literals_are_banned_outside_ui(self) -> None:
        diagnostics = scan_source(
            "use crate::prelude::*;\nfn view() { row.padding(8); column.spacing([4, 6]); panel.padding(-1.5); }\n",
            Path("crates/binaries/gui/src/settings/view.rs"),
        )
        self.assertEqual(len(diagnostics), 3)
        self.assertTrue(all("numeric" in item.message for item in diagnostics))

    def test_numeric_literals_in_value_wrappers_are_banned(self) -> None:
        diagnostics = scan_source(
            "use crate::prelude::*;\nfn view() { "
            "row.padding(4 + theme::GAP); "
            "row.spacing(4u16.into()); "
            "row.padding(Padding { left: 4, ..Padding::ZERO }); "
            "row.spacing(helper(4)); "
            "row.spacing(if count > 0 { 4 } else { theme::GAP }); }\n",
            Path("crates/binaries/gui/src/settings/view.rs"),
        )
        self.assertEqual(len(diagnostics), 5)
        self.assertTrue(all("numeric" in item.message for item in diagnostics))

    def test_numeric_conditions_do_not_flag_token_valued_branches(self) -> None:
        source = (
            "use crate::prelude::*;\nfn view() { "
            "row.spacing(if count > 0 { Gap::Md } else { Gap::Sm }); "
            "row.padding(match count { 4 => Gap::Md, _ => Gap::Sm }); }\n"
        )
        self.assertEqual(
            scan_source(source, Path("crates/binaries/gui/src/settings/view.rs")),
            [],
        )

    def test_spacing_tokens_and_padding_structs_are_allowed(self) -> None:
        source = (
            "use crate::prelude::*;\nfn view() { row.padding(Space::Md); column.spacing(Gap::Small); "
            "panel.padding(iced::Padding { top: Gap::Sm, ..Default::default() }); }\n"
        )
        self.assertEqual(
            scan_source(source, Path("crates/binaries/gui/src/settings/view.rs")),
            [],
        )

    def test_numeric_spacing_is_allowed_inside_ui(self) -> None:
        self.assertEqual(
            scan_source(
                "use crate::prelude::*;\nfn component() { row.padding([4, 8]).spacing(2); }\n",
                Path("crates/binaries/gui/src/ui/components.rs"),
            ),
            [],
        )


    def test_visual_literals_are_banned_in_screens(self) -> None:
        source = (
            "use crate::prelude::*;\nconst ROW_H: f32 = 34.0;\nfn view() { "
            "l.label(name, 13.0, color); icon(Icon::X, 12.0, color); x.width(Length::Fixed(20.0)); "
            "text(a).size(12); Border { radius: 8.0.into(), ..Default::default() }; }\n"
        )
        diagnostics = scan_source(source, Path("crates/binaries/gui/src/settings/view.rs"))
        self.assertEqual(len(diagnostics), 7, [item.message for item in diagnostics])

    def test_literals_inside_view_macros_are_banned(self) -> None:
        source = (
            "use crate::prelude::*;\nfn view() { column![row![x.width(1)].spacing(2), "
            "Space::new().height(HAIR)]; }\n"
        )
        diagnostics = scan_source(source, Path("crates/binaries/gui/src/settings/view.rs"))
        self.assertEqual(len(diagnostics), 2, [item.message for item in diagnostics])

    def test_literals_are_banned_in_token_only_components(self) -> None:
        source = "use crate::prelude::*;\nfn view() { container(x).width(12.0); }\n"
        banned = scan_source(source, Path("crates/binaries/gui/src/ui/markdown/mod.rs"))
        allowed = scan_source(source, Path("crates/binaries/gui/src/ui/action/mod.rs"))
        self.assertEqual((len(banned), len(allowed)), (1, 0))

    def test_zero_ratios_and_token_modules_are_allowed(self) -> None:
        source = (
            "use crate::prelude::*;\nfn view() { row.padding([0.0, gap]); "
            "x.width(Length::FillPortion(2)); }\n"
        )
        self.assertEqual(scan_source(source, Path("crates/binaries/gui/src/settings/view.rs")), [])
        tokens = "use crate::prelude::*;\nconst GAP: f32 = 6.0;\n"
        self.assertEqual(scan_source(tokens, Path("crates/binaries/gui/src/theme/tokens.rs")), [])
        self.assertEqual(scan_source(tokens, Path("crates/binaries/gui/src/dock/spring.rs")), [])

    def test_widget_impls_are_only_allowed_in_the_host(self) -> None:
        source = (
            "use crate::prelude::*;\n"
            "impl<M> iced::advanced::Widget<M, Theme, Renderer> for Raw {}\n"
            "impl Widget<M, Theme, Renderer> for Other {}\n"
            "impl<M> Custom<M> for Fine {}\n"
        )
        banned = scan_source(source, Path("crates/binaries/gui/src/ui/bar/mod.rs"))
        allowed = scan_source(source, Path("crates/binaries/gui/src/ui/host/mod.rs"))
        self.assertEqual((len(banned), len(allowed)), (2, 0))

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
