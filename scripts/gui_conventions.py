"""AST-based GUI-only component policy checks."""

from __future__ import annotations

import os
from pathlib import Path
from typing import Iterable

from tree_sitter import Language, Node, Query, QueryCursor
import tree_sitter_rust


GUI_SOURCE_PARTS = ("crates", "binaries", "gui", "src")
GUI_UI_PARTS = (*GUI_SOURCE_PARTS, "ui")
GUI_CLIPPY_LINTS = frozenset({"all", "style", "disallowed_methods", "disallowed_types"})
GUI_SPACING_METHODS = frozenset({"padding", "spacing"})
RUST_LANGUAGE = Language(tree_sitter_rust.language())
CALL_QUERY = Query(RUST_LANGUAGE, "(call_expression function: (_) @function) @call")


def _node_text(node: Node, source: bytes) -> str:
    return source[node.start_byte : node.end_byte].decode("utf-8", errors="replace")


def _display_column(source: bytes, row: int, byte_column: int) -> int:
    lines = source.splitlines()
    line = lines[row] if row < len(lines) else b""
    return len(line[:byte_column].decode("utf-8", errors="replace")) + 1


def _walk_nodes(root: Node) -> Iterable[Node]:
    stack = [root]
    while stack:
        node = stack.pop()
        yield node
        stack.extend(reversed(node.named_children))


def _path_has_parts(path: Path, parts: tuple[str, ...]) -> bool:
    path_parts = Path(os.path.normpath(path.as_posix())).parts
    return any(path_parts[index : index + len(parts)] == parts for index in range(len(path_parts)))


def _gui_ui_source(path: Path) -> bool:
    return path.suffix == ".rs" and _path_has_parts(path, GUI_UI_PARTS)


def _gui_source_outside_ui(path: Path) -> bool:
    return (
        path.suffix == ".rs"
        and _path_has_parts(path, GUI_SOURCE_PARTS)
        and not _gui_ui_source(path)
    )


def _attribute_name(attribute: Node, source: bytes) -> str | None:
    return next(
        (_node_text(child, source) for child in attribute.named_children if child.type == "identifier"),
        None,
    )


def _attribute_lint_names(attribute: Node, source: bytes) -> frozenset[str]:
    token_tree = next(
        (child for child in attribute.named_children if child.type == "token_tree"),
        None,
    )
    if token_tree is None:
        return frozenset()
    identifiers = {
        _node_text(node, source)
        for node in _walk_nodes(token_tree)
        if node.type == "identifier"
    }
    if "clippy" not in identifiers:
        return frozenset()
    return frozenset(identifiers & GUI_CLIPPY_LINTS)


def _attribute_has_reason(attribute: Node, source: bytes) -> bool:
    token_tree = next(
        (child for child in attribute.named_children if child.type == "token_tree"),
        None,
    )
    if token_tree is None:
        return False
    nodes = list(_walk_nodes(token_tree))
    has_reason = any(
        node.type == "identifier" and _node_text(node, source) == "reason"
        for node in nodes
    )
    return has_reason and any(
        node.type in {"string_literal", "raw_string_literal"}
        and _string_literal_content(_node_text(node, source)).strip()
        for node in nodes
    )


def _string_literal_content(literal: str) -> str:
    if literal.startswith('r'):
        quote = literal.find('"')
        if quote < 0:
            return ""
        hashes = literal[1:quote]
        suffix = '"' + hashes
        return literal[quote + 1 : -len(suffix)] if literal.endswith(suffix) else ""
    return literal[1:-1] if literal.startswith('"') and literal.endswith('"') else ""


def _clippy_scope_diagnostics(root: Node, source: bytes, path: Path) -> list[tuple[int, int, str]]:
    diagnostics: list[tuple[int, int, str]] = []
    in_ui = _gui_ui_source(path)
    for node in _walk_nodes(root):
        if node.type not in {"attribute_item", "inner_attribute_item"}:
            continue
        attribute = next(
            (child for child in node.named_children if child.type == "attribute"),
            None,
        )
        if attribute is None:
            continue
        name = _attribute_name(attribute, source)
        if name not in {"expect", "allow"}:
            continue
        lints = _attribute_lint_names(attribute, source)
        identifiers = {
            _node_text(item, source)
            for item in _walk_nodes(attribute)
            if item.type == "identifier"
        }
        broad_allow = name == "allow" and (
            "all" in lints or "style" in lints or "warnings" in identifiers
        )
        targeted = bool(lints & (GUI_CLIPPY_LINTS - {"all", "style"}))
        broad_expect = name == "expect" and bool(lints & {"all", "style"})
        if not targeted and not broad_allow and not broad_expect:
            continue
        row, byte_column = node.start_point
        location = (row + 1, _display_column(source, row, byte_column))
        if name == "allow":
            message = (
                "Clippy disallowed-widget lint may not be suppressed with #[allow] or broad lint-group allow; "
                "use a scoped #[expect] in gui/src/ui/"
            )
        elif broad_expect:
            message = "broad Clippy #[expect] is forbidden; expect only disallowed_methods or disallowed_types"
        elif not in_ui:
            message = (
                "Clippy disallowed-widget #[expect] is allowed only under "
                "crates/binaries/gui/src/ui/"
            )
        elif not _attribute_has_reason(attribute, source):
            message = "Clippy disallowed-widget #[expect] must include a non-empty reason"
        else:
            continue
        diagnostics.append((*location, message))
    return diagnostics


def _contains_numeric_literal(node: Node) -> bool:
    if node.type in {"integer_literal", "float_literal"}:
        return True
    if node.type == "if_expression":
        return any(
            _contains_numeric_literal(branch)
            for name in ("consequence", "alternative")
            if (branch := node.child_by_field_name(name)) is not None
        )
    if node.type == "match_expression":
        body = node.child_by_field_name("body")
        return body is not None and _contains_numeric_literal(body)
    if node.type == "match_arm":
        value = node.child_by_field_name("value")
        return value is not None and _contains_numeric_literal(value)
    if node.type in {"match_pattern", "match_pattern_list"}:
        return False
    return any(_contains_numeric_literal(child) for child in node.named_children)


def _spacing_diagnostics(root: Node, source: bytes, path: Path) -> list[tuple[int, int, str]]:
    if not _gui_source_outside_ui(path):
        return []
    diagnostics: list[tuple[int, int, str]] = []
    for function in QueryCursor(CALL_QUERY).captures(root).get("function", []):
        if function.type != "field_expression":
            continue
        field = function.child_by_field_name("field")
        if field is None or _node_text(field, source) not in GUI_SPACING_METHODS:
            continue
        call = function.parent
        arguments = None if call is None else call.child_by_field_name("arguments")
        argument = None if arguments is None else next(iter(arguments.named_children), None)
        if argument is None or not _contains_numeric_literal(argument):
            continue
        row, byte_column = function.start_point
        method = _node_text(field, source)
        diagnostics.append(
            (
                row + 1,
                _display_column(source, row, byte_column),
                f"numeric {method} is forbidden outside gui/src/ui/; use a theme spacing token",
            )
        )
    return diagnostics


def gui_policy_diagnostics(root: Node, source: bytes, path: Path) -> list[tuple[int, int, str]]:
    """Return scoped-Clippy and numeric GUI spacing/padding diagnostics."""

    return [
        *_clippy_scope_diagnostics(root, source, path),
        *_spacing_diagnostics(root, source, path),
    ]
