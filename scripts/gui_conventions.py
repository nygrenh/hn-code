"""AST-based GUI-only component policy checks."""

from __future__ import annotations

import os
import re
from pathlib import Path
from typing import Iterable

from tree_sitter import Language, Node, Parser
import tree_sitter_rust


GUI_SOURCE_PARTS = ("crates", "binaries", "gui", "src")
GUI_UI_PARTS = (*GUI_SOURCE_PARTS, "ui")
GUI_TOKEN_PARTS = (*GUI_SOURCE_PARTS, "theme")
# The only place that may implement iced's widget trait.
GUI_HOST_PARTS = (*GUI_UI_PARTS, "host")
# Components built only from tokens; the primitives under ui/ may name raw sizes.
GUI_COMPONENT_DIRS = frozenset({
    "approval", "bubble", "callout", "chip", "choice_row", "code_block", "diff_view", "file_row", "folder", "markdown",
    "menu", "pane_header", "popover", "pressable", "problem", "surface", "thought", "tone",
    "tool_row",
})
# Geometry and motion engines may name their own constants.
GUI_ENGINE_PARTS = ((*GUI_SOURCE_PARTS, "anim"), (*GUI_SOURCE_PARTS, "dock"))
GUI_CLIPPY_LINTS = frozenset({"all", "style", "disallowed_methods", "disallowed_types"})
# Calls and struct fields whose arguments are visual dimensions.
GUI_VISUAL_CALLS = frozenset({
    "Fixed", "blur", "center", "center_x", "center_y", "gap", "height", "icon", "label",
    "line_height", "max_height", "max_width", "min_height", "min_width", "mono", "mono_para",
    "pad", "padding", "para", "radius", "rounded", "size", "spacing", "status_dot",
    "text_size", "width", "with_metrics",
})
GUI_VISUAL_FIELDS = frozenset({"blur_radius", "height", "padding", "radius", "size", "spacing", "width"})
# Macros whose arguments are view expressions.
GUI_VIEW_MACROS = frozenset({"column", "row", "stack", "vec"})
RUST_PARSER = Parser(Language(tree_sitter_rust.language()))
# Ratios, not sizes.
GUI_RATIO_CALLS = frozenset({"FillPortion"})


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


def _is_zero(node: Node, source: bytes) -> bool:
    text = _node_text(node, source).replace("_", "")
    return re.fullmatch(r"0+(\.0*)?([iuf]\d+|[iu]size)?", text) is not None


def _call_name(function: Node, source: bytes) -> str | None:
    if function.type == "field_expression":
        field = function.child_by_field_name("field")
        return None if field is None else _node_text(field, source)
    if function.type == "scoped_identifier":
        name = function.child_by_field_name("name")
        return None if name is None else _node_text(name, source)
    if function.type == "identifier":
        return _node_text(function, source)
    return None


def _contains_numeric_literal(node: Node, source: bytes) -> bool:
    if node.type in {"integer_literal", "float_literal"}:
        return not _is_zero(node, source)
    if node.type == "if_expression":
        return any(
            _contains_numeric_literal(branch, source)
            for name in ("consequence", "alternative")
            if (branch := node.child_by_field_name(name)) is not None
        )
    if node.type == "match_expression":
        body = node.child_by_field_name("body")
        return body is not None and _contains_numeric_literal(body, source)
    if node.type == "match_arm":
        value = node.child_by_field_name("value")
        return value is not None and _contains_numeric_literal(value, source)
    if node.type in {"match_pattern", "match_pattern_list", "closure_expression", "macro_invocation"}:
        return False
    if node.type == "call_expression":
        function = node.child_by_field_name("function")
        if function is not None and _call_name(function, source) in GUI_RATIO_CALLS:
            return False
    return any(_contains_numeric_literal(child, source) for child in node.named_children)


def _gui_component_source(path: Path) -> bool:
    return any(_path_has_parts(path, (*GUI_UI_PARTS, name)) for name in GUI_COMPONENT_DIRS)


def _gui_screen_source(path: Path) -> bool:
    return (
        (_gui_source_outside_ui(path) or _gui_component_source(path))
        and not _path_has_parts(path, GUI_TOKEN_PARTS)
        and "tests" not in path.parts
    )


def _view_macro_roots(node: Node, source: bytes) -> Iterable[tuple[Node, bytes]]:
    """Re-parse a view macro's arguments as an array, keeping every position."""

    name = node.child_by_field_name("macro")
    if name is None or _node_text(name, source).rsplit("::", 1)[-1] not in GUI_VIEW_MACROS:
        return
    tree = next((child for child in node.named_children if child.type == "token_tree"), None)
    if tree is None or tree.end_byte - tree.start_byte < 2:
        return
    masked = bytearray(byte if byte == 0x0A else 0x20 for byte in source)
    masked[tree.start_byte : tree.end_byte] = source[tree.start_byte : tree.end_byte]
    masked[tree.start_byte] = ord("[")
    masked[tree.end_byte - 1] = ord("]")
    text = bytes(masked)
    yield RUST_PARSER.parse(text).root_node, text


def _screen_nodes(root: Node, source: bytes) -> Iterable[tuple[Node, bytes]]:
    for node in _walk_nodes(root):
        yield node, source
        if node.type == "macro_invocation":
            for inner, text in _view_macro_roots(node, source):
                yield from _screen_nodes(inner, text)


def _literal_diagnostics(root: Node, source: bytes, path: Path) -> list[tuple[int, int, str]]:
    if not _gui_screen_source(path):
        return []
    engine = any(_path_has_parts(path, parts) for parts in GUI_ENGINE_PARTS)
    found: list[tuple[Node, str]] = []
    for node, text in _screen_nodes(root, source):
        if node.type == "call_expression":
            function = node.child_by_field_name("function")
            arguments = node.child_by_field_name("arguments")
            if function is None or arguments is None:
                continue
            name = _call_name(function, text)
            if name not in GUI_VISUAL_CALLS:
                continue
            if any(_contains_numeric_literal(arg, text) for arg in arguments.named_children):
                field = function.child_by_field_name("field") if function.type == "field_expression" else None
                found.append((function if field is None else field, name))
        elif node.type == "field_initializer":
            field = node.child_by_field_name("field")
            value = node.child_by_field_name("value")
            if field is None or value is None:
                continue
            name = _node_text(field, text)
            if name in GUI_VISUAL_FIELDS and _contains_numeric_literal(value, text):
                found.append((field, name))
        elif node.type == "const_item" and not engine:
            kind = node.child_by_field_name("type")
            value = node.child_by_field_name("value")
            if kind is None or value is None or _node_text(kind, text) != "f32":
                continue
            if _contains_numeric_literal(value, text):
                found.append((node, "constant"))
    diagnostics: list[tuple[int, int, str]] = []
    for node, name in found:
        row, byte_column = node.start_point
        diagnostics.append(
            (
                row + 1,
                _display_column(source, row, byte_column),
                f"numeric {name} is forbidden in screens and token-only components; use a theme token",
            )
        )
    return diagnostics


def _widget_impl_diagnostics(root: Node, source: bytes, path: Path) -> list[tuple[int, int, str]]:
    if not _path_has_parts(path, GUI_SOURCE_PARTS) or _path_has_parts(path, GUI_HOST_PARTS):
        return []
    diagnostics: list[tuple[int, int, str]] = []
    for node in _walk_nodes(root):
        trait = node.child_by_field_name("trait") if node.type == "impl_item" else None
        if trait is None:
            continue
        name = _node_text(trait, source).split("<", 1)[0].rstrip(":").rsplit("::", 1)[-1]
        if name != "Widget":
            continue
        row, byte_column = node.start_point
        diagnostics.append(
            (
                row + 1,
                _display_column(source, row, byte_column),
                "iced Widget may only be implemented in ui/host; implement ui::host::Custom",
            )
        )
    return diagnostics


def gui_policy_diagnostics(root: Node, source: bytes, path: Path) -> list[tuple[int, int, str]]:
    """Return scoped-Clippy, number-literal and widget-impl diagnostics."""

    return [
        *_clippy_scope_diagnostics(root, source, path),
        *_literal_diagnostics(root, source, path),
        *_widget_impl_diagnostics(root, source, path),
    ]
