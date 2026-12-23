"""Numbers of one trial, and their distribution per arm and stratum."""

from __future__ import annotations

import ast
import json
import re
import statistics
from collections import Counter, defaultdict
from collections.abc import Iterable, Mapping, Sequence

from scripts.eval.driver import SCRIPT_TOOL, Trial, unfinished

# Compared between arms task by task.
PAIRED = ("rounds", "input_tokens", "output_tokens", "run_script_calls", "calls_per_script",
          "scripts_calculating", "costly_runs")  # fmt: skip
MUTATING = frozenset({"edit", "write", "run_command"})
# Statuses of calls that never started.
REFUSED = frozenset({"denied", "not_permitted", "approval_timed_out"})
# Fixed lines of a script result, as the model sees it.
NOTHING_RAN = "No tool calls ran."
# Begins the form of a result that the host adds by itself.
FORM = "\n[form of its `"
CALCULATING = frozenset({"math", "random"})
OPERATORS = (ast.Mult, ast.Div, ast.FloorDiv, ast.Mod, ast.Pow)
EFFECTS_REMAIN = "Calls made before failure (effects are not undone)"


def measure(trial: Trial) -> dict[str, object]:
    records = trial.records
    turns = _of(records, "turn_finished")
    started = [at for at, record in records if record.get("type") == "turn_started"]
    requests = [at for at, record in records if record.get("type") == "tool_args_delta"]
    ended = [at for at, record in records if record.get("type") == "turn_finished"]
    outcomes = [record.get("outcome") for record in turns]
    completed = bool(turns) and all(outcome == "completed" for outcome in outcomes)
    # Title requests offer no tools and say nothing about the task.
    calls = [call for call in trial.recording.calls if call.ended is not None]
    waits = [call.first_byte - call.started for call in calls if call.first_byte is not None]
    return {
        "correct": completed and not trial.timed_out and not trial.problems,
        "problems": trial.problems,
        "costly_runs": trial.costly_runs,
        "outcome": "timeout" if trial.timed_out else (outcomes[-1] if outcomes else None),
        "failure_class": next((r.get("failure_class") for r in turns if r.get("failure_class")), None),
        "context_failure": any(r.get("failure_class") == "context_too_large" for r in turns),
        "wall_s": _seconds(trial.sent, ended[-1:]),
        "queue_s": _seconds(trial.sent, started[:1]),
        "first_request_s": _seconds(trial.sent, requests[:1]),
        "rounds": _total(turns, "rounds"),
        "input_tokens": _total(turns, "input_tokens"),
        "output_tokens": _total(turns, "output_tokens"),
        "cache_read_tokens": _total(turns, "cache_read_tokens"),
        "cost_usd": _total(turns, "cost_usd"),
        "model_calls": len(trial.recording.calls),
        "model_errors": sum(call.status != 200 for call in trial.recording.calls),
        "model_first_byte_s": round(statistics.median(waits), 3) if waits else None,
        "request_bytes": sum(call.request_bytes for call in trial.recording.calls),
        **_calls(trial),
        **_scripts(trial.recording.conversation),
    }


def _calls(trial: Trial) -> dict[str, object]:
    """Figures over the calls that reached a tool: direct ones and those scripts made.

    A figure the transcript cannot support is None.
    """
    records = [(at, r) for at, r in trial.records if r.get("type") == "tool_call"]
    scripts = [record for _, record in records if record.get("tool") == SCRIPT_TOOL]
    calls: list[dict[str, object]] = []
    inner = sum(len(trial.children[str(script["tool_call"])]) for script in scripts)
    for _, record in records:
        if record.get("tool") == SCRIPT_TOOL:
            calls += trial.children[str(record["tool_call"])]
        else:
            calls.append(record)
    failed = [_failed(call) for call in calls]
    figures: dict[str, object] = {
        # A script's calls carry no time and do not say whether their output was cut.
        "first_action_s": None if scripts else _seconds(trial.sent, [at for at, _ in records[:1]]),
        "truncated_outputs": None if scripts else sum(bool(c.get("truncated")) for c in calls),
        "tool_calls": len(calls),
        "tool_errors": sum(failed),
        "max_consecutive_errors": _longest_run(failed),
        "nonzero_exits": sum(call.get("exit_code") not in (0, None) for call in calls),
        "denied": sum(call.get("status") == "denied" for call in calls),
        "repeated_effects": _repeated(
            call for call in calls if call.get("tool") in MUTATING and call.get("status") == "ok"
        ),
        "command_reruns": _repeated(
            call
            for call in calls
            if call.get("tool") == "run_command" and call.get("status") not in REFUSED
        ),
        "run_script_calls": len(scripts),
        "calls_per_script": round(inner / len(scripts), 2) if scripts else None,
        "run_script_errors": sum(_failed(script) for script in scripts),
    }
    # Calls of a turn that never reported its end may be missing.
    return dict.fromkeys(figures) if unfinished(trial.records) else figures


def _failed(call: Mapping[str, object]) -> bool:
    return call.get("status") not in ("ok", None)


def _repeated(calls: Iterable[Mapping[str, object]]) -> int | None:
    """Calls identical to an earlier one; None when arguments cut short leave it open."""
    whole: Counter[tuple[str, str]] = Counter()
    cut: Counter[tuple[str, str, str]] = Counter()
    for call in calls:
        tool = str(call.get("tool"))
        text = str(call.get("args", call.get("args_preview")))
        try:
            whole[tool, json.dumps(json.loads(text), sort_keys=True)] += 1
        except ValueError:
            cut[tool, str(call.get("args_size")), text] += 1
    if any(count > 1 for count in cut.values()):
        return None
    return sum(count - 1 for count in whole.values())


def _scripts(conversation: Mapping[str, object]) -> dict[str, object]:
    """Script figures from the last request; a call whose result the model never saw is left out."""
    messages = conversation.get("messages")
    results: dict[str, str] = {}
    scripts: list[tuple[str, str]] = []
    for message in messages if isinstance(messages, list) else []:
        if message.get("role") == "tool":
            results[str(message.get("tool_call_id"))] = str(message.get("content"))
        for call in message.get("tool_calls") or []:
            if call["function"]["name"] == SCRIPT_TOOL:
                scripts.append((str(call["id"]), str(call["function"]["arguments"])))
    seen = [(arguments, results[call]) for call, arguments in scripts if call in results]
    rejected = [NOTHING_RAN in result for _, result in seen]
    fixed = sum(
        was and later.startswith("ok") for was, (_, later) in zip(rejected, seen[1:], strict=False)
    )
    sizes = [_source(arguments) for arguments, _ in seen]
    return {
        "scripts": len(seen),
        "scripts_without_calls": sum(rejected),
        "scripts_fixed_by_next": fixed,
        "scripts_failed_after_calls": sum(EFFECTS_REMAIN in result for _, result in seen),
        "scripts_reading_output": _using("read_output", seen),
        "scripts_recalling_results": _using("recall", seen),
        "scripts_calling_shape": _using("shape", seen),
        "results_with_form": sum(FORM in result for _, result in seen),
        "scripts_loading_values": _using("load", seen),
        "scripts_calculating": sum(
            result.startswith("ok") and _calculates(_code(arguments) or "")
            for arguments, result in seen
        ),
        "script_bytes": sum(size for size, _ in sizes),
        "script_escape_bytes": sum(escape for _, escape in sizes),
        "script_malformed_args": sum(size == 0 for size, _ in sizes),
    }


def _using(function: str, seen: Iterable[tuple[str, str]]) -> int:
    """Scripts whose source calls `function`, without those that made no call and failed."""
    pattern = re.compile(rf"(?<![\w.]){function}\(")
    return sum(
        NOTHING_RAN not in result and pattern.search(_code(arguments) or "") is not None
        for arguments, result in seen
    )


def _calculates(code: str) -> bool:
    """Whether the source multiplies, divides, takes a power or uses `math` or `random`."""
    try:
        nodes = list(ast.walk(ast.parse(code)))
    except (SyntaxError, ValueError, RecursionError):
        return False
    return any(_arithmetic(node) for node in nodes)


def _arithmetic(node: ast.AST) -> bool:
    if isinstance(node, ast.Import):
        return any(alias.name in CALCULATING for alias in node.names)
    if isinstance(node, ast.ImportFrom):
        return node.module in CALCULATING
    if isinstance(node, ast.AugAssign):
        return isinstance(node.op, OPERATORS)
    # `"-" * 40` and `"%d" % n` build text.
    return (
        isinstance(node, ast.BinOp)
        and isinstance(node.op, OPERATORS)
        and not any(_text(side) for side in (node.left, node.right))
    )


def _text(node: ast.expr) -> bool:
    return isinstance(node, ast.JoinedStr) or (
        isinstance(node, ast.Constant) and isinstance(node.value, (str, bytes))
    )


def _code(arguments: str) -> str | None:
    try:
        code = json.loads(arguments)["code"]
    except (ValueError, KeyError, TypeError):
        return None
    return code if isinstance(code, str) else None


def _source(arguments: str) -> tuple[int, int]:
    """Source bytes and the bytes JSON escaping adds to them; zeros for unusable arguments."""
    code = _code(arguments)
    if code is None:
        return 0, 0
    size = len(code.encode())
    return size, len(json.dumps(code, ensure_ascii=False).encode()) - size - len('""')


def summarize(rows: Iterable[Mapping[str, object]]) -> dict[str, dict[str, dict[str, object]]]:
    """arm -> stratum -> figure -> min, median, max and the sorted values."""
    groups: defaultdict[tuple[str, str], list[Mapping[str, object]]] = defaultdict(list)
    for row in rows:
        groups[str(row["arm"]), str(row["stratum"])].append(row)
    summary: dict[str, dict[str, dict[str, object]]] = {}
    for (arm, stratum), members in sorted(groups.items()):
        figures: dict[str, object] = {
            "trials": len(members),
            "correct": sum(row.get("correct") is True for row in members),
            "harness_errors": sum("error" in row for row in members),
        }
        for name in sorted({name for row in members for name in row}):
            values = sorted(
                value
                for row in members
                if isinstance(value := row.get(name), (int, float)) and not isinstance(value, bool)
            )
            if values and name != "trial":
                figures[name] = {
                    "min": values[0],
                    "median": statistics.median(values),
                    "max": values[-1],
                    "values": values,
                }
        summary.setdefault(arm, {})[stratum] = figures
    return summary


def table(summary: Mapping[str, Mapping[str, Mapping[str, object]]]) -> str:
    """Markdown; each cell is `median (min-max)`. The JSON summary has every figure."""
    shown = ("wall_s", "first_request_s", "rounds", "input_tokens", "output_tokens", "cost_usd",
             "tool_errors", "run_script_calls", "calls_per_script", "scripts_without_calls",
             "scripts_failed_after_calls")  # fmt: skip
    lines = [
        "| arm | stratum | correct | " + " | ".join(shown) + " |",
        "| --- | --- | --- |" + " --- |" * len(shown),
    ]
    for arm, strata in summary.items():
        for stratum, figures in strata.items():
            cells = [_cell(figures.get(name)) for name in shown]
            correct = f"{figures['correct']}/{figures['trials']}"
            lines.append(f"| {arm} | {stratum} | {correct} | " + " | ".join(cells) + " |")
    return "\n".join(lines) + "\n"


def by_task(rows: Iterable[Mapping[str, object]]) -> dict[str, dict[str, dict[str, object]]]:
    """task -> arm -> trials, correct, harness errors and medians; tasks and arms as first run."""
    groups: dict[str, dict[str, list[Mapping[str, object]]]] = {}
    for row in rows:
        groups.setdefault(str(row["task"]), {}).setdefault(str(row["arm"]), []).append(row)
    return {
        task: {
            arm: {
                "trials": len(members),
                "correct": sum(row.get("correct") is True for row in members),
                "harness_errors": sum("error" in row for row in members),
                **{name: _median(members, name) for name in PAIRED},
            }
            for arm, members in arms.items()
        }
        for task, arms in groups.items()
    }


def _median(rows: Iterable[Mapping[str, object]], name: str) -> float | None:
    values = [value for row in rows if isinstance(value := row.get(name), (int, float))]
    return statistics.median(values) if values else None


def task_table(tasks: Mapping[str, Mapping[str, Mapping[str, object]]]) -> str:
    """Markdown with the arms of a task on adjacent lines; figures are medians."""
    lines = [
        "| task | arm | correct | " + " | ".join(PAIRED) + " |",
        "| --- | --- | --- |" + " --- |" * len(PAIRED),
    ]
    for task, arms in tasks.items():
        for arm, figures in arms.items():
            values = [figures[name] for name in PAIRED]
            cells = ["-" if value is None else f"{value:.10g}" for value in values]
            correct = f"{figures['correct']}/{figures['trials']}"
            lines.append(f"| {task} | {arm} | {correct} | " + " | ".join(cells) + " |")
    return "\n".join(lines) + "\n"


def _cell(figure: object) -> str:
    if not isinstance(figure, dict):
        return "-"
    return f"{figure['median']:g} ({figure['min']:g}-{figure['max']:g})"


def _of(
    records: Sequence[tuple[float, dict[str, object]]], kind: str
) -> list[dict[str, object]]:
    return [record for _, record in records if record.get("type") == kind]


def _seconds(start: float, at: Sequence[float]) -> float | None:
    return round(at[0] - start, 3) if at else None


def _total(turns: Sequence[Mapping[str, object]], name: str) -> float | int | None:
    """Sum over the turns that report it; None when none does."""
    values = [float(str(turn[name])) for turn in turns if turn.get(name) is not None]
    total = sum(values)
    return None if not values else int(total) if total.is_integer() else total


def _longest_run(failed: Sequence[bool]) -> int:
    longest = current = 0
    for value in failed:
        current = current + 1 if value else 0
        longest = max(longest, current)
    return longest
