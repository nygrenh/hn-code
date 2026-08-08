import unittest
from pathlib import Path

from check_conventions import scan_source


class CheckConventionsTests(unittest.TestCase):
    def test_direct_tau_error_constructor_is_reported(self) -> None:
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


if __name__ == "__main__":
    unittest.main()
