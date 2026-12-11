#!/usr/bin/env python3
"""Check hn-code-specific Rust conventions.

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
expansion. The global-state rule rejects ``static mut`` and statics or
``thread_local!`` values whose type names interior-mutable state in library
crates' non-test code; immutable statics, including ``OnceLock``/``LazyLock``
of immutable values, are allowed.
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path
from typing import Iterable, Sequence

from tree_sitter import Language, Node, Parser, Query, QueryCursor
import tree_sitter_rust

from gui_conventions import gui_policy_diagnostics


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
PRELUDE_IMPORT = "use crate::prelude::*;"
SUPPORT_MODULES = frozenset({"prelude.rs", "re_exports.rs"})
ROOT_FILES = frozenset({"lib.rs", "main.rs"})
# Type names that make a static process-global mutable state.
MUTABLE_STATE_TYPE = re.compile(
    r"\b(?:Mutex|RwLock|ReentrantMutex|Condvar|Atomic\w*|Cell|RefCell|UnsafeCell"
    r"|SyncUnsafeCell|Semaphore|Notify|mpsc|watch|broadcast)\b"
)
GLOBAL_STATE_MACROS = frozenset({"thread_local", "lazy_static"})
CFG_TEST = re.compile(r"^cfg\s*\(\s*(?:test\s*\)|all\s*\(\s*test\b)")
# Reviewed exceptions: (path suffix, static name) -> reason.
GLOBAL_STATE_ALLOWLIST: dict[tuple[str, str], str] = {}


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


def _needs_prelude_import(path: Path) -> bool:
    return "src" in path.parts and path.suffix == ".rs" and path.name not in ROOT_FILES | SUPPORT_MODULES


def _preamble_index(lines: Sequence[str]) -> int:
    index = 1 if lines and lines[0].startswith("#!") and not lines[0].startswith("#![") else 0
    while index < len(lines):
        line = lines[index].lstrip()
        if line.startswith("//!"):
            index += 1
            continue
        if not line.startswith("#!["):
            break
        depth = line.count("[") - line.count("]")
        index += 1
        while depth > 0 and index < len(lines):
            depth += lines[index].count("[") - lines[index].count("]")
            index += 1
    return index


def _has_prelude_import(source: bytes) -> bool:
    lines = source.decode("utf-8", errors="replace").splitlines()
    index = _preamble_index(lines)
    return index < len(lines) and re.fullmatch(r"\s*use\s+crate::prelude::\*\s*;\s*", lines[index]) is not None


def _module_name(node: Node, source: bytes) -> str | None:
    name = node.child_by_field_name("name")
    return None if name is None else _node_text(name, source)


def _inline_support_modules(root: Node, source: bytes) -> list[Node]:
    return [
        node
        for node in root.children
        if node.type == "mod_item"
        and _module_name(node, source) in {"prelude", "re_exports"}
        and node.child_by_field_name("body") is not None
    ]


def _layout_diagnostics(root: Node, source: bytes, path: Path) -> list[Diagnostic]:
    diagnostics: list[Diagnostic] = []
    if path.name in ROOT_FILES:
        for module in _inline_support_modules(root, source):
            row, column = module.start_point
            diagnostics.append(Diagnostic(path, row + 1, _display_column(source, row, column), f"inline {_module_name(module, source)} module is forbidden; move its body to an external module file src/<module>.rs"))
    if _needs_prelude_import(path) and not _has_prelude_import(source):
        diagnostics.append(Diagnostic(path, 1, 1, f"Rust source must begin with {PRELUDE_IMPORT}"))
    return diagnostics


def _insert_prelude_import(source: bytes) -> bytes:
    root = _parser().parse(source).root_node
    ranges = [
        (
            node.start_byte,
            node.end_byte
            + (2 if source[node.end_byte : node.end_byte + 2] == b"\r\n" else 1 if source[node.end_byte : node.end_byte + 1] == b"\n" else 0),
        )
        for node in root.children
        if node.type == "use_declaration"
        and _node_text(node, source).strip() == PRELUDE_IMPORT
    ]
    for start, end in reversed(ranges):
        source = source[:start] + source[end:]
    lines = source.decode("utf-8").splitlines(keepends=True)
    index = _preamble_index(lines)
    return ("".join(lines[:index]) + PRELUDE_IMPORT + "\n" + "".join(lines[index:])).encode()


def _fix_inline_support_modules(source: bytes) -> tuple[bytes, list[tuple[str, bytes]]]:
    modules = _inline_support_modules(_parser().parse(source).root_node, source)
    replacements: list[tuple[int, int, bytes]] = []
    files: list[tuple[str, bytes]] = []
    for module in modules:
        name = _module_name(module, source)
        body = module.child_by_field_name("body")
        if name is not None and body is not None:
            replacements.append((module.start_byte, module.end_byte, source[module.start_byte:body.start_byte].rstrip() + b";"))
            files.append((name, source[body.start_byte + 1 : body.end_byte - 1].lstrip()))
    fixed = source
    for start, end, replacement in reversed(replacements):
        fixed = fixed[:start] + replacement + fixed[end:]
    return fixed, files


def _write_files_atomically(files: Sequence[tuple[Path, bytes]]) -> None:
    """Stage every generated file before replacing any destination."""

    staged: list[tuple[Path, Path]] = []
    try:
        for destination, contents in files:
            with tempfile.NamedTemporaryFile(
                dir=destination.parent,
                prefix=f".{destination.name}.",
                delete=False,
            ) as temporary_file:
                temporary_file.write(contents)
                temporary_file.flush()
                os.fsync(temporary_file.fileno())
                staged.append((Path(temporary_file.name), destination))
        for temporary, destination in staged:
            os.replace(temporary, destination)
    finally:
        for temporary, _destination in staged:
            try:
                temporary.unlink()
            except FileNotFoundError:
                pass


def fix_file(path: Path) -> list[Diagnostic]:
    original = path.read_bytes()
    source = original
    generated: list[tuple[Path, bytes]] = []
    if path.name in ROOT_FILES:
        root = _parser().parse(source).root_node
        destinations = [path.parent / f"{_module_name(module, source)}.rs" for module in _inline_support_modules(root, source)]
        conflicts = sorted(destination for destination in destinations if destination.exists())
        if conflicts:
            return [Diagnostic(path, 1, 1, "cannot autofix inline support module because the destination already exists: " + conflicts[0].name)]
        source, support_files = _fix_inline_support_modules(source)
        for name, body in support_files:
            generated.append((path.parent / f"{name}.rs", body.rstrip() + b"\n"))
    if _needs_prelude_import(path):
        source = _insert_prelude_import(source)
    if source != original:
        generated.append((path, source))
    if generated:
        try:
            _write_files_atomically(generated)
        except OSError as error:
            return [Diagnostic(path, 1, 1, f"cannot autofix {path.name}: {error}")]
    return scan_source(source, path)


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


def _is_library_source(path: Path, repository_root: Path | None) -> bool:
    parts = path.parts
    if "src" not in parts or "fuzz" in parts:
        return False
    index = len(parts) - 1 - parts[::-1].index("src")
    inner = parts[index + 1 :]
    if not inner or inner[0] in {"tests", "bin"} or inner == ("main.rs",):
        return False
    if repository_root is not None:
        src = (path if path.is_absolute() else repository_root / path).parents[len(inner) - 1]
        if not (src / "lib.rs").is_file() and (src / "main.rs").is_file():
            return False
    return True


def _is_cfg_test(node: Node, source: bytes) -> bool:
    """Return whether ``node`` or an enclosing item is ``#[cfg(test)]``."""

    current: Node | None = node
    while current is not None:
        sibling = current.prev_named_sibling
        while sibling is not None and sibling.type in {"attribute_item", "line_comment", "block_comment"}:
            attribute = next((child for child in sibling.named_children if child.type == "attribute"), None)
            if attribute is not None and CFG_TEST.match(_node_text(attribute, source)):
                return True
            sibling = sibling.prev_named_sibling
        current = current.parent
    return False


def _has_inner_cfg_test(root: Node, source: bytes) -> bool:
    for child in root.children:
        if child.type == "inner_attribute_item":
            attribute = next((item for item in child.named_children if item.type == "attribute"), None)
            if attribute is not None and CFG_TEST.match(_node_text(attribute, source)):
                return True
    return False


def _global_state_diagnostics(
    root: Node, source: bytes, path: Path, repository_root: Path | None
) -> list[Diagnostic]:
    if not _is_library_source(path, repository_root) or _has_inner_cfg_test(root, source):
        return []
    diagnostics: list[Diagnostic] = []
    stack: list[Node] = [root]
    while stack:
        node = stack.pop()
        stack.extend(reversed(node.children))
        message = None
        name = ""
        if node.type == "static_item":
            name_node = node.child_by_field_name("name")
            type_node = node.child_by_field_name("type")
            name = "" if name_node is None else _node_text(name_node, source)
            if any(child.type == "mutable_specifier" for child in node.children):
                message = f"static mut {name} is process-global mutable state"
            elif type_node is not None and MUTABLE_STATE_TYPE.search(_node_text(type_node, source)):
                message = f"static {name} holds process-global mutable state"
        elif node.type == "macro_invocation" and node.children:
            macro = _node_text(node.children[0], source).split("::")[-1]
            body = next((child for child in node.children if child.type == "token_tree"), None)
            if macro in GLOBAL_STATE_MACROS and body is not None and MUTABLE_STATE_TYPE.search(_node_text(body, source)):
                name = _first_identifier(body) or ""
                message = f"{macro}! {name} holds process-global mutable state"
        if message is None or _is_cfg_test(node, source):
            continue
        if any(path.as_posix().endswith(suffix) and allowed == name for suffix, allowed in GLOBAL_STATE_ALLOWLIST):
            continue
        row, byte_column = node.start_point
        diagnostics.append(
            Diagnostic(
                path,
                row + 1,
                _display_column(source, row, byte_column),
                message + "; library crates must not keep it (inject state or use a test-only constructor)",
            )
        )
    return diagnostics


def scan_source(
    source: bytes | str,
    path: Path = Path("<source>"),
    *,
    repository_root: Path | None = None,
) -> list[Diagnostic]:
    """Return hn-code convention diagnostics for one Rust source."""

    source_bytes = source.encode("utf-8") if isinstance(source, str) else source
    root = _parser().parse(source_bytes).root_node
    error_types = _local_error_types(root, source_bytes)
    diagnostics = _layout_diagnostics(root, source_bytes, path)
    diagnostics.extend(
        Diagnostic(path, line, column, message)
        for line, column, message in gui_policy_diagnostics(root, source_bytes, path)
    )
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
                        "direct hn-code error construction is forbidden; use the "
                        "crate-local generated error macro"
                    ),
                )
            )
    diagnostics.extend(_sqlx_diagnostics(root, source_bytes, path))
    diagnostics.extend(_global_state_diagnostics(root, source_bytes, path, repository_root))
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


def _crate_root(path: Path) -> Path | None:
    for candidate in (path.parent, *path.parent.parents):
        if (candidate / "Cargo.toml").is_file() and (candidate / "src").is_dir():
            for name in ROOT_FILES:
                root = candidate / "src" / name
                if root.is_file():
                    return root
    return None


def parse_args(argv: Sequence[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", nargs="*", help="Rust files selected by hk")
    parser.add_argument(
        "--files-from-stdin",
        action="store_true",
        help="read one selected path per line from stdin",
    )
    parser.add_argument("--all", action="store_true", help="scan all Rust files")
    parser.add_argument("--fix", action="store_true", help="apply layout fixes before checking")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(sys.argv[1:] if argv is None else argv)
    root = repository_root()
    stdin_paths = sys.stdin.read().splitlines() if args.files_from_stdin else []
    paths = selected_paths(root, [*args.paths, *stdin_paths], args.all)
    roots = {_crate_root(path) for path in paths}
    paths = sorted(set(paths) | {item for item in roots if item is not None})
    if args.fix:
        for path in paths:
            fix_file(path)
        paths = selected_paths(root, [*args.paths, *stdin_paths], args.all)
        roots = {_crate_root(path) for path in paths}
        paths = sorted(set(paths) | {item for item in roots if item is not None})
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
