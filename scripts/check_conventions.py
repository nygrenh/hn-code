#!/usr/bin/env python3
"""Check Tau-specific Rust conventions.

This script intentionally uses the Nix-provided Python environment declared in
``flake.nix``.  Keeping Tree-sitter in Nix avoids hook-time network access and
keeps the manual hk hook reproducible in CI.  The checker is dependency-light
apart from ``tree-sitter`` and ``tree-sitter-rust``.

The error-construction rule finds direct construction of an error type declared by the
crate's ``error_base::define_error!`` invocation.  It deliberately reports
only local paths (``Error::new`` and ``crate::Error::new`` forms), so unrelated
errors from dependencies are not mistaken for the crate's own error.  The
error-base implementation itself is exempt because it implements and tests the
constructors used by the generated macros. The SQLx rule requires compile-time
query macros instead of runtime query functions. Alias handling is
conservative: Tree-sitter parses syntax, not Rust name resolution or macro
expansion.
"""

from __future__ import annotations

import argparse
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Iterable, Sequence

from tree_sitter import Language, Node, Parser, Query, QueryCursor
import tree_sitter_rust


CONSTRUCTOR_NAMES = frozenset(
    {
        "new",
        "new_with_source",
        "new_with_context",
        "new_with_source_and_context",
        "new_with_traces",
        "new_with_traces_and_location",
    }
)
SQLX_QUERY_FUNCTIONS = frozenset(
    {"query", "query_as", "query_scalar", "query_file", "query_file_as"}
)
ERROR_BASE_RELATIVE_PATH = Path("crates/foundation/base/error-base")

RUST_LANGUAGE = Language(tree_sitter_rust.language())
CALL_QUERY = Query(
    RUST_LANGUAGE,
    "(call_expression function: (_) @function) @call",
)


@dataclass(frozen=True)
class Diagnostic:
    path: Path
    line: int
    column: int
    message: str

    def format(self) -> str:
        return f"{self.path}:{self.line}:{self.column}: {self.message}"


def _parser() -> Parser:
    return Parser(RUST_LANGUAGE)


def _node_text(node: Node, source: bytes) -> str:
    return source[node.start_byte : node.end_byte].decode("utf-8", errors="replace")


def _first_identifier(node: Node) -> str | None:
    if node.type == "identifier":
        text = node.text
        return None if text is None else text.decode("utf-8", errors="replace")
    for child in node.children:
        identifier = _first_identifier(child)
        if identifier is not None:
            return identifier
    return None


def _local_error_types(root: Node, source: bytes) -> frozenset[str]:
    """Return error type names declared by this crate's error macro."""

    names: set[str] = set()
    stack: list[Node] = [root]
    while stack:
        node = stack.pop()
        if node.type == "macro_invocation":
            macro_path = node.children[0] if node.children else None
            if macro_path is not None and _node_text(macro_path, source).split("::")[-1] == "define_error":
                token_tree = next(
                    (child for child in node.children if child.type == "token_tree"),
                    None,
                )
                if token_tree is not None:
                    error_type = _first_identifier(token_tree)
                    if error_type is not None:
                        names.add(error_type)
        stack.extend(reversed(node.children))
    return frozenset(names)


def _callee_parts(function: Node, source: bytes) -> tuple[str, str] | None:
    """Return ``(type_path, constructor)`` for a scoped call target."""

    if function.type != "scoped_identifier":
        return None
    text = _node_text(function, source)
    type_path, separator, constructor = text.rpartition("::")
    if not separator or not type_path or constructor not in CONSTRUCTOR_NAMES:
        return None
    return type_path, constructor


def _is_local_error_path(type_path: str, error_types: frozenset[str]) -> bool:
    segments = type_path.split("::")
    if not segments or segments[-1] not in error_types:
        return False
    if segments[0] in {"std", "core", "alloc"}:
        return False
    return len(segments) == 1 or segments[0] in {"crate", "self", "super"}


def _display_column(source: bytes, row: int, byte_column: int) -> int:
    line = source.splitlines()[row] if row < len(source.splitlines()) else b""
    prefix = line[:byte_column].decode("utf-8", errors="replace")
    return len(prefix) + 1


def _is_error_base(path: Path, repository_root: Path | None) -> bool:
    if repository_root is None:
        return False
    if path.is_absolute():
        try:
            relative = path.resolve().relative_to(repository_root.resolve())
        except ValueError:
            return False
    else:
        relative = path
    return relative.parts[: len(ERROR_BASE_RELATIVE_PATH.parts)] == ERROR_BASE_RELATIVE_PATH.parts


def _imported_sqlx_functions(root: Node, source: bytes) -> frozenset[str]:
    """Return local names imported from SQLx query functions."""

    names: set[str] = set()
    stack: list[Node] = [root]
    while stack:
        node = stack.pop()
        if node.type == "use_as_clause":
            scoped = next(
                (child for child in node.children if child.type == "scoped_identifier"),
                None,
            )
            identifiers = [child for child in node.children if child.type == "identifier"]
            if scoped is not None and identifiers:
                path = _node_text(scoped, source)
                function = path.rsplit("::", maxsplit=1)[-1]
                if path.startswith("sqlx::") and function in SQLX_QUERY_FUNCTIONS:
                    names.add(_node_text(identifiers[-1], source))
        elif node.type == "use_declaration":
            scoped = next(
                (child for child in node.children if child.type == "scoped_identifier"),
                None,
            )
            if scoped is not None:
                path = _node_text(scoped, source)
                function = path.rsplit("::", maxsplit=1)[-1]
                if path.startswith("sqlx::") and function in SQLX_QUERY_FUNCTIONS:
                    names.add(function)
        stack.extend(reversed(node.children))
    return frozenset(names)


def _sqlx_function(function: Node, source: bytes, imported: frozenset[str]) -> str | None:
    if function.type == "generic_function":
        target = next(
            (child for child in function.children if child.type in {"identifier", "scoped_identifier"}),
            None,
        )
        return None if target is None else _sqlx_function(target, source, imported)
    if function.type == "identifier":
        name = _node_text(function, source)
        return name if name in imported else None
    if function.type != "scoped_identifier":
        return None
    prefix, separator, name = _node_text(function, source).rpartition("::")
    if separator and prefix == "sqlx" and name in SQLX_QUERY_FUNCTIONS:
        return name
    return None


def _sqlx_diagnostics(root: Node, source: bytes, path: Path) -> list[Diagnostic]:
    imported = _imported_sqlx_functions(root, source)
    diagnostics: list[Diagnostic] = []
    for function in QueryCursor(CALL_QUERY).captures(root).get("function", []):
        if _sqlx_function(function, source, imported) is None:
            continue
        row, byte_column = function.start_point
        diagnostics.append(
            Diagnostic(
                path=path,
                line=row + 1,
                column=_display_column(source, row, byte_column),
                message=(
                    "untyped SQLx query is forbidden; use the corresponding "
                    "compile-time SQLx macro (for example, sqlx::query!)"
                ),
            )
        )
    return diagnostics


def scan_source(
    source: bytes | str,
    path: Path = Path("<source>"),
    *,
    repository_root: Path | None = None,
) -> list[Diagnostic]:
    """Return Tau convention diagnostics for one Rust source."""

    source_bytes = source.encode("utf-8") if isinstance(source, str) else source
    root = _parser().parse(source_bytes).root_node
    error_types = _local_error_types(root, source_bytes)
    diagnostics: list[Diagnostic] = []
    if error_types and not _is_error_base(path, repository_root):
        captures = QueryCursor(CALL_QUERY).captures(root)
        for function in captures.get("function", []):
            parts = _callee_parts(function, source_bytes)
            if parts is None:
                continue
            type_path, _constructor = parts
            if not _is_local_error_path(type_path, error_types):
                continue
            row, byte_column = function.start_point
            diagnostics.append(
                Diagnostic(
                    path=path,
                    line=row + 1,
                    column=_display_column(source_bytes, row, byte_column),
                    message=(
                        "direct Tau error construction is forbidden; use the "
                        "crate-local generated error macro"
                    ),
                )
            )
    diagnostics.extend(_sqlx_diagnostics(root, source_bytes, path))
    return diagnostics


def repository_root() -> Path:
    try:
        result = subprocess.run(
            ["git", "rev-parse", "--show-toplevel"],
            check=True,
            capture_output=True,
            text=True,
        )
    except (OSError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"unable to find the Git repository root: {error}") from error
    return Path(result.stdout.strip()).resolve()


def selected_paths(root: Path, paths: Iterable[str], scan_all: bool) -> list[Path]:
    if scan_all:
        candidates = root.rglob("*.rs")
    else:
        candidates = (root / path for path in paths)
    result: set[Path] = set()
    for candidate in candidates:
        resolved = candidate.resolve()
        if resolved.is_file() and resolved.suffix == ".rs":
            result.add(resolved)
    return sorted(result)


def parse_args(argv: Sequence[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", nargs="*", help="Rust files selected by hk")
    parser.add_argument(
        "--files-from-stdin",
        action="store_true",
        help="read one selected path per line from stdin",
    )
    parser.add_argument("--all", action="store_true", help="scan all Rust files")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(sys.argv[1:] if argv is None else argv)
    root = repository_root()
    stdin_paths = sys.stdin.read().splitlines() if args.files_from_stdin else []
    paths = selected_paths(root, [*args.paths, *stdin_paths], args.all)
    diagnostics = []
    for path in paths:
        diagnostics.extend(
            scan_source(path.read_bytes(), path.relative_to(root), repository_root=root)
        )
    for diagnostic in diagnostics:
        print(diagnostic.format(), file=sys.stderr)
    return int(bool(diagnostics))


if __name__ == "__main__":
    raise SystemExit(main())
