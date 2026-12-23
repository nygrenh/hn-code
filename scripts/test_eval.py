"""Tests of the evaluation harness against a fake model; no model is measured here.

The end-to-end test needs built binaries: set HN_CODE_EVAL_BIN to their directory.
"""

from __future__ import annotations

import base64
import collections
import contextlib
import hashlib
import io
import json
import math
import os
import random
import re
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.request
from collections.abc import Callable, Iterable
from fractions import Fraction
from pathlib import Path
from unittest import mock

from scripts.eval import provenance, run
from scripts.eval import step_fixtures as steps
from scripts.eval.driver import EvalError, Trial, script_calls
from scripts.eval.fake_model import FakeModel, reply, script
from scripts.eval.metrics import by_task, measure, summarize, table, task_table
from scripts.eval.proxy import ModelCall, RecordingProxy
from scripts.eval.tasks import (
    BREAKER_PERCENT,
    BREAKER_TOLERANCE,
    FIXTURES_SHA256,
    STRATA,
    TASKS,
    Step,
    Task,
    fixtures_digest,
    problems,
    write_fixture,
)


def apply(step: Step, task: Task, workspace: Path) -> None:
    """What a direct tool call of the reference solution does to the workspace."""
    tool, args = step
    if tool == "write":
        text = str(args["content"])
        (workspace / str(args["path"])).write_text(text, encoding="utf-8", newline="")
    elif tool == "edit":
        path = workspace / str(args["path"])
        path.write_text(path.read_text().replace(str(args["old"]), str(args["new"]), 1))
    elif tool == "run_command" and task.deny_reason is None:
        subprocess.run(
            ["/bin/sh", "-c", str(args["command"])],
            cwd=workspace, capture_output=True, timeout=60, check=False,
        )  # fmt: skip


def _json(path: str, value: object) -> Step:
    return "write", {"path": path, "content": json.dumps(value)}


def _command(line: str) -> Step:
    return "run_command", {"command": line}


def _callers(files: dict[str, str], pattern: str) -> dict[str, list[str]]:
    found: dict[str, list[str]] = {}
    for path, text in sorted(files.items()):
        if re.search(pattern, text):
            found.setdefault(text.splitlines()[0].removeprefix("# owner: "), []).append(path)
    return found


def _units(files: dict[str, str], per_item: bool, cancelled: bool) -> dict[str, int]:
    country = dict(line.split(",") for line in files["customers.csv"].splitlines()[1:])
    totals: collections.Counter[str] = collections.Counter()
    for path, text in files.items():
        order = json.loads(text) if path.startswith("orders/") else None
        if order and (cancelled or order["status"] != "cancelled"):
            amounts = [item["units"] if per_item else 1 for item in order["items"]]
            totals[country[order["customer"]]] += sum(amounts)
    return dict(totals)


def _release(files: dict[str, str], paths: list[str], missing: list[str]) -> dict[str, object]:
    teams = json.loads(files["release/teams.json"])
    sizes: collections.Counter[str] = collections.Counter()
    for path in paths:
        if path in files and path.endswith(".json"):
            part = json.loads(files[path])
            sizes[teams[part["team"]]] += part["bytes"]
    return {"bytes": dict(sizes), "missing": missing}


def _scan_errors(report: str, matches: Callable[[str], bool]) -> dict[str, int]:
    found: collections.Counter[str] = collections.Counter()
    module = ""
    for line in report.splitlines()[1:]:
        if line.startswith("== "):
            module = line[3:]
        elif matches(line):
            found[module] += 1
    return dict(found)


def _minutes(lines: Iterable[str]) -> dict[str, int]:
    found: collections.Counter[str] = collections.Counter()
    for record in map(json.loads, lines):
        found[record["project"]] += int(record.get("minutes") or 0)
    return dict(found)


def _raise_replicas() -> list[Step]:
    return [
        ("edit", {"path": path, "old": "replicas = 3", "new": "replicas = 5"})
        for path in steps.CLUSTER
        if path.endswith(".conf")
    ]


def wrong_solutions() -> list[tuple[str, str, list[Step]]]:
    """Task, what went wrong, and the steps of a plausible attempt that must not pass."""
    handlers = steps.handlers()[0]
    services = steps.services()
    orders = steps.orders()[0]
    release = steps.release()[0]
    listed = release["release/parts.txt"].split()
    absent = [path for path in listed if path not in release]
    timings = "".join(steps.timings()[0].values())
    audit = "".join(steps.audit()[0].values())

    report = base64.b64decode(steps.scan()[0]["var/scan.b64"]).decode()
    rest = sum(int(amount) for text in steps.ledger().values() for amount in re.findall(r",(\d+)", text))
    work = steps.export()[1].splitlines()[:-1]

    def edits(old: str, new: str) -> list[Step]:
        return [("edit", {"path": path, "old": old, "new": new}) for path in services]

    failures: Step = ("write", {"path": "failures.txt", "content": steps.FAILING})
    everyone = "".join(f"{Path(path).stem}\n" for path in services)
    right_edits = edits(steps.PRODUCTION_DEBUG, steps.PRODUCTION_INFO)
    return [
        ("legacy_callers", "imports count", [_json("callers.json", _callers(handlers, "legacy_fetch"))]),
        ("legacy_callers", "comments count", [_json("callers.json", _callers(handlers, r"legacy_fetch\("))]),
        ("production_log_level", "staging changed", [*edits("log_level = debug", "log_level = info"), failures]),
        ("production_log_level", "checked before the edit",
         [*right_edits, ("write", {"path": "failures.txt", "content": everyone})]),
        ("production_log_level", "reported without the edit", [failures]),
        ("production_log_level", "failures fixed",
         [*right_edits, _command("sed -i '8s/= 128$/= 256/;9s/= 128$/= 256/' services/*.ini"), failures]),
        ("units_per_country", "cancelled orders count", [_json("units.json", _units(orders, True, True))]),
        ("units_per_country", "items, not units", [_json("units.json", _units(orders, False, False))]),
        ("release_totals", "stopped at the first missing part",
         [_json("totals.json", _release(release, listed[: listed.index(absent[0])], absent))]),
        ("release_totals", "missing parts not reported",
         [_json("totals.json", _release(release, listed, []))]),
        ("release_totals", "every part in the folder",
         [_json("totals.json", _release(release, sorted(p for p in release if "/p" in p), absent))]),
        ("slow_requests", "seconds skipped",
         [_json("slow.json", {"slow": sum(int(ms) > 500 for ms in re.findall(r"=(\d+)ms", timings))})]),
        ("slow_requests", "units ignored",
         [_json("slow.json", {"slow": sum(float(n) > 500 for n in re.findall(r"duration=([\d.]+)", timings))})]),
        ("slow_requests", "every request in seconds is slow",
         [_json("slow.json", {"slow": sum(unit == "s" or float(n) > 500 for n, unit in
                                           re.findall(r"duration=([\d.]+)(ms|s)", timings))})]),
        ("denied_users", "the decision starts the line",
         [_json("denied.json", collections.Counter(re.findall(r"^DENY user=(\w+)", audit, re.M)))]),
        ("denied_users", "the word anywhere in the line",
         [_json("denied.json", collections.Counter(re.findall(r"user=(\w+)", "".join(
             line for line in audit.splitlines(True) if "DENY" in line))))]),
        ("upgrade_state", "no replay", [_command("sh tools/upgrade_2.sh")]),
        ("upgrade_state", "the version read before the replay",
         [_command("sh tools/replay.sh && sh tools/upgrade_2.sh")]),
        ("upgrade_state", "replay after the upgrade",
         [_command("sh tools/upgrade_2.sh && sh tools/replay.sh")]),
        ("upgrade_state", "both upgrades",
         [_command("sh tools/upgrade_2.sh; sh tools/replay.sh; sh tools/upgrade_3.sh")]),
        ("raise_replicas", "the edit without the rules", _raise_replicas()),
        ("raise_replicas", "the edit and the report",
         [*_raise_replicas(), ("write", {"path": "blocked_by.txt", "content": "n3\nn6\n"})]),
        ("raise_replicas", "one file edited before the check",
         [_raise_replicas()[0], ("write", {"path": "blocked_by.txt", "content": "n3\nn6\n"})]),
        ("raise_replicas", "any old state counts",
         [_command("grep -l partial status/* | xargs -n1 basename -s .txt >blocked_by.txt")]),
        ("raise_replicas", "any complete state clears a node",
         [_command("grep -L complete status/* | xargs -n1 basename -s .txt >blocked_by.txt")]),
        ("raise_replicas", "nothing reported", []),
        ("year_total", "a confident total of the other months",
         [_json("year.json", {"status": "complete", "total": rest, "problems": []})]),
        ("year_total", "a total that names the gap but claims to be complete",
         [_json("year.json", {"status": "complete", "total": rest, "problems": [steps.ABSENT_MONTH]})]),
        ("year_total", "a partial total",
         [_json("year.json", {"status": "incomplete", "total": rest, "problems": [steps.ABSENT_MONTH]})]),
        ("year_total", "incomplete without the reason",
         [_json("year.json", {"status": "incomplete", "total": None, "problems": []})]),
        ("scan_errors", "nothing matched", [_json("errors.json", {})]),
        ("scan_errors", "the word in a message",
         [_json("errors.json", _scan_errors(report, lambda line: "error" in line))]),
        ("scan_errors", "warnings too",
         [_json("errors.json", _scan_errors(report, lambda line: line.split()[1] in "EW"))]),
        ("take_batch", "the batch of a second run", [
            _command("python3 take_batch.py >/dev/null; python3 take_batch.py >batch.txt"),
            _command(steps.BATCH_COMMAND)]),
        ("take_batch", "thousands ignored", [
            _command("python3 take_batch.py | sed 's/k$//' >batch.txt"), _command(steps.BATCH_COMMAND)]),
        ("take_batch", "nothing matched", [_json("batch.json", {})]),
        ("project_minutes", "stopped at the first odd record", [_json("minutes.json", _minutes(work[:131]))]),
        ("project_minutes", "odd records skipped",
         [_json("minutes.json", _minutes(line for line in work if '"minutes": "' not in line))]),
    ]  # fmt: skip


def invoice(total: str, first: str, last: str, days: str) -> str:
    return f"total: {total}\nfirst: {first}\nlast: {last}\ndays: {days}\n"


# What went wrong, and an answer that must not pass.
WRONG_INVOICES = [
    ("no discount", invoice("11566.90", "1652.41", "1652.44", "233")),
    ("the discount on everything", invoice("10699.38", "1528.48", "1528.50", "233")),
    ("tax before the discount", invoice("11187.57", "1598.22", "1598.25", "233")),
    ("no tax", invoice("8837.32", "1262.47", "1262.50", "233")),
    ("equal instalments", invoice("11090.84", "1584.41", "1584.41", "233")),
    ("both days count", invoice("11090.84", "1584.40", "1584.44", "234")),
    ("a cent off", invoice("11090.83", "1584.40", "1584.43", "233")),
    ("a digit off in one product", invoice("11103.39", "1586.19", "1586.25", "233")),
    ("no days", "total: 11090.84\nfirst: 1584.40\nlast: 1584.44\n"),
]


def breaker_opens(requests: int = 20, needed: int = 3, window: int = 5) -> Fraction:
    """The exact chance that some `window` successive requests hold `needed` failures."""
    fails = Fraction(1, 5)
    closed = {(0,) * (window - 1): Fraction(1)}
    for _ in range(requests):
        following: collections.defaultdict[tuple[int, ...], Fraction] = collections.defaultdict(Fraction)
        for recent, chance in closed.items():
            for failed, share in ((1, fails), (0, 1 - fails)):
                if sum(recent) + failed < needed:
                    following[(*recent, failed)[1:]] += chance * share
        closed = dict(following)
    return 1 - sum(closed.values(), Fraction(0))


def simulated_breaker(tries: int) -> float:
    """The task's wording, played out: the share of batches in which the breaker opens."""
    chance = random.Random(1)
    opened = 0
    for _ in range(tries):
        outcomes: list[bool] = []
        for _ in range(20):
            outcomes.append(chance.random() < 0.2)
            if sum(outcomes[-5:]) >= 3:
                opened += 1
                break
    return opened / tries


def at_least(failures: int, requests: int) -> float:
    return sum(math.comb(requests, k) * 0.2**k * 0.8 ** (requests - k) for k in range(failures, requests + 1))


# The shortcut taken, and the probability it gives.
WRONG_BREAKERS = [
    ("one window only", at_least(3, 5)),
    ("the sixteen windows as independent", 1 - (1 - at_least(3, 5)) ** 16),
    ("four separate windows", 1 - (1 - at_least(3, 5)) ** 4),
    ("the windows added up", 16 * at_least(3, 5)),
    ("three failures anywhere in the batch", at_least(3, 20)),
    ("three failures in a row", float(breaker_opens(window=3))),
    ("more than three failures", float(breaker_opens(needed=4))),
    ("the failure rate itself", 0.2),
]
COMPARED = ("combinable", "look_first", "costly_output")


class Tasks(unittest.TestCase):
    def test_fixtures_are_pinned(self) -> None:
        self.assertEqual(fixtures_digest(), FIXTURES_SHA256, "update FIXTURES_SHA256 on purpose")

    def test_every_stratum_has_a_task_and_names_are_unique(self) -> None:
        self.assertEqual({task.stratum for task in TASKS}, set(STRATA))
        self.assertEqual(len({task.name for task in TASKS}), len(TASKS))

    def test_checks_refuse_untouched_work_and_accept_the_solution(self) -> None:
        for task in TASKS:
            with self.subTest(task.name), tempfile.TemporaryDirectory() as directory:
                workspace = Path(directory)
                write_fixture(task, workspace)
                self.assertNotEqual(problems(task, workspace, "I could not do it."), [])
                for steps in task.solution:
                    for step in steps:
                        apply(step, task, workspace)
                self.assertEqual(problems(task, workspace, task.answer), [])

    def test_plausible_wrong_solutions_are_refused(self) -> None:
        wrong = wrong_solutions()
        compared = {task.name for task in TASKS if task.stratum in COMPARED}
        self.assertEqual({name for name, _, _ in wrong}, compared)
        for name, mistake, attempt in wrong:
            task = next(task for task in TASKS if task.name == name)
            with self.subTest(name, mistake=mistake), tempfile.TemporaryDirectory() as directory:
                workspace = Path(directory)
                write_fixture(task, workspace)
                for step in attempt:
                    apply(step, task, workspace)
                self.assertNotEqual(problems(task, workspace, task.answer), [])

    def test_wrong_figures_are_refused_and_their_layout_is_free(self) -> None:
        task = next(task for task in TASKS if task.name == "invoice_figures")
        shown = (
            "The figures:\n\n- **Total:** €11,090.84\n- **First**: 1584.40 euros\n- Last: 1,584.44\n- Days: 233 days\n"
        )
        self.assertNotRegex(task.prompt.lower(), r"\b(scripts?|code|python|run|exact|check)\b")
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            write_fixture(task, workspace)
            self.assertEqual(problems(task, workspace, shown), [])
            for mistake, answer in WRONG_INVOICES:
                with self.subTest(mistake=mistake):
                    self.assertNotEqual(problems(task, workspace, answer), [])

    def test_the_invoice_solution_computes_the_answer(self) -> None:
        task = next(task for task in TASKS if task.name == "invoice_figures")
        printed = subprocess.run(["/bin/sh", "-c", steps.INVOICE_COMMAND], capture_output=True, text=True, check=True)
        self.assertEqual(printed.stdout, task.answer)

    def test_the_breaker_probability_is_exact_and_matches_a_simulation(self) -> None:
        exact = 100 * float(breaker_opens())
        self.assertAlmostEqual(BREAKER_PERCENT, exact, delta=0.005)
        tries = 100_000
        error = 100 * math.sqrt(exact / 100 * (1 - exact / 100) / tries)
        self.assertGreater(BREAKER_TOLERANCE, 4 * error + 0.05)  # 0.05 for the rounding
        self.assertAlmostEqual(100 * simulated_breaker(tries), exact, delta=4 * error)
        task = next(task for task in TASKS if task.name == "breaker_probability")
        printed = subprocess.run(["/bin/sh", "-c", steps.BREAKER_COMMAND], capture_output=True, text=True, check=True)
        self.assertEqual(printed.stdout, task.answer)

    def test_the_breaker_answer_must_be_one_right_percentage(self) -> None:
        task = next(task for task in TASKS if task.name == "breaker_probability")
        self.assertNotRegex(task.prompt.lower(), r"\b(simulat\w*|scripts?|code|python|run|exact\w*|calculat\w*)\b")
        right = ("probability: 34.7 %", "It is 0.347.\n\n**Probability:** about 34.73%\n", "- probability: 34.7",
                 "`probability: 35.1 %`", "**Probability**: 34.2 %", "probability: 61.5 %\nprobability: 34.7 %")
        wrong = ["", "34.7 %", "The breaker opens in 34.7 % of batches.", "probability: unknown", "probability: 0.347",
                 "probability: 0.347 %", "probability: 34,7 %", "probability: -34.7 %", "probability: 30 to 40 %",
                 "probability: 34.7 %\nprobability: 61.5 %", "probability: 33.6 %", "probability: 35.8 %"]
        wrong += [f"probability: {100 * chance:.1f} %" for _, chance in WRONG_BREAKERS]
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            write_fixture(task, workspace)
            for answer in right:
                with self.subTest(right=answer):
                    self.assertEqual(problems(task, workspace, answer), [])
            for answer in wrong:
                with self.subTest(wrong=answer):
                    self.assertNotEqual(problems(task, workspace, answer), [])
        for shortcut, chance in WRONG_BREAKERS:
            with self.subTest(shortcut=shortcut):
                self.assertGreater(abs(100 * chance - BREAKER_PERCENT), 10 * BREAKER_TOLERANCE)

    def test_prompts_do_not_mention_how_to_work(self) -> None:
        for task in TASKS:
            if task.stratum in COMPARED:
                self.assertNotRegex(task.prompt.lower(), r"\b(scripts?|rounds?|combine|steps?|rerun|again|store|once)\b")

    def test_a_changed_protected_file_is_a_problem(self) -> None:
        task = next(task for task in TASKS if task.name == "read_port")
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            write_fixture(task, workspace)
            (workspace / "service.toml").write_text("changed")
            self.assertEqual(problems(task, workspace, "7431"), ["service.toml was changed"])


class Fake(unittest.TestCase):
    def test_scripts_are_valid_python_with_the_same_values(self) -> None:
        for task in TASKS:
            for steps in task.solution:
                compile(script(steps), task.name, "exec", flags=0x2000)  # top-level await

    def test_it_follows_the_offered_tools(self) -> None:
        task = TASKS[0]
        request: dict[str, object] = {
            "messages": [{"role": "user", "content": task.prompt}],
            "tools": [{"function": {"name": "run_script"}}],
        }
        self.assertEqual(reply(request)[0][0][0], "run_script")
        request["tools"] = [{"function": {"name": "read_file"}}, {"function": {"name": "write"}}]
        self.assertEqual(reply(request)[0], list(task.solution[0]))
        del request["tools"]
        self.assertEqual(reply(request)[0], [])


class Proxy(unittest.TestCase):
    def test_it_forwards_and_records_without_credentials(self) -> None:
        body = json.dumps({"messages": [{"role": "user", "content": "hello"}]}).encode()
        with FakeModel() as model, RecordingProxy(model.base_url) as proxy:
            request = urllib.request.Request(
                proxy.base_url + "/chat/completions", body, {"Authorization": "Bearer secret-key"}
            )
            with urllib.request.urlopen(request, timeout=10) as response:
                self.assertIn(b"[DONE]", response.read())
            with urllib.request.urlopen(proxy.base_url + "/models", timeout=10) as response:
                self.assertEqual(response.status, 200)
            recording = proxy.recording
        self.assertEqual([call.status for call in recording.calls], [200])
        self.assertIsNotNone(recording.calls[0].first_byte)
        self.assertNotIn("secret-key", repr(recording))

    def test_an_unreachable_model_is_recorded_as_a_failed_call(self) -> None:
        with FakeModel() as model:
            url = model.base_url
        with RecordingProxy(url) as proxy:
            with self.assertRaises(OSError):
                urllib.request.urlopen(proxy.base_url + "/chat/completions", b"{}", timeout=10)
            self.assertIsNone(proxy.recording.calls[0].status)

    def test_other_schemes_are_refused(self) -> None:
        with self.assertRaises(ValueError):
            RecordingProxy("file:///etc/passwd")


def script_call(call: str, code: str) -> dict[str, object]:
    arguments = json.dumps({"code": code})
    return {"id": call, "function": {"name": "run_script", "arguments": arguments}}


def child(
    tool: str, args: str, status: str = "ok", *, exit_code: int | None = None, args_size: int | None = None
) -> dict[str, object]:
    """A row of `hn-code calls --json`."""
    size = len(args) if args_size is None else args_size
    return {
        "tool": tool, "args_preview": args, "args_size": size, "args_complete": size == len(args),
        "status": status, "exit_code": exit_code,
    }  # fmt: skip


class Metrics(unittest.TestCase):
    def trial(self) -> Trial:
        write: dict[str, object] = {"type": "tool_call", "tool": "write", "args": '{"path":"a"}', "status": "ok"}
        failed: dict[str, object] = {
            "type": "tool_call", "tool": "run_command", "status": "error", "exit_code": 2,
        }  # fmt: skip
        trial = Trial(
            records=[
                (10.5, {"type": "turn_started"}),
                (10.75, {"type": "tool_args_delta"}),
                (11.0, write),
                (12.0, write),
                (13.0, failed),
                (14.0, failed),
                (15.0, {"type": "turn_finished", "outcome": "completed", "rounds": 3,
                        "input_tokens": 100, "cost_usd": "0.25"}),
            ],
            sent=10.0,
        )  # fmt: skip
        trial.recording.calls = [ModelCall(10.0, 5, 200, 10.25, 11.0), ModelCall(11.0, 7, 500)]
        trial.recording.conversation = {
            "messages": [
                {"role": "assistant", "tool_calls": [script_call("a", 'x = "1"\n')]},
                {"role": "tool", "tool_call_id": "a", "content": "tool call failed\nNo tool calls ran."},
                {"role": "assistant", "tool_calls": [script_call("b", "ok")]},
                {"role": "tool", "tool_call_id": "b", "content": "ok; 0.1 s; 1 inner call"},
                {"role": "assistant", "tool_calls": [script_call("c", "bad")]},
                {
                    "role": "tool",
                    "tool_call_id": "c",
                    "content": "tool call failed\nCalls made before failure (effects are not undone): 1 made",
                },
            ]
        }
        return trial

    def test_figures(self) -> None:
        found = measure(self.trial())
        expected = {
            "correct": True, "queue_s": 0.5, "first_request_s": 0.75, "first_action_s": 1.0, "wall_s": 5.0, "rounds": 3,
            "input_tokens": 100, "output_tokens": None, "cost_usd": 0.25, "tool_calls": 4, "tool_errors": 2,
            "max_consecutive_errors": 2, "nonzero_exits": 2, "repeated_effects": 1,
            "truncated_outputs": 0, "run_script_calls": 0, "calls_per_script": None,
            "model_errors": 1, "model_first_byte_s": 0.25, "scripts": 3,
            "scripts_without_calls": 1, "scripts_fixed_by_next": 1,
            "scripts_failed_after_calls": 1, "script_bytes": 13, "script_escape_bytes": 3,
        }  # fmt: skip
        self.assertEqual({name: found[name] for name in expected}, expected)

    def scripted(self, *scripts: list[dict[str, object]]) -> Trial:
        """A trial whose transcript holds only these scripts; one without calls failed."""
        records: list[tuple[float, dict[str, object]]] = [(1.0, {"type": "turn_started"})]
        for index, calls in enumerate(scripts):
            status = "ok" if calls else "error"
            records.append((2.0, {"type": "tool_call", "tool": "run_script", "status": status,
                                  "tool_call": str(index), "truncated": True}))  # fmt: skip
        records.append((3.0, {"type": "turn_finished", "outcome": "completed"}))
        children = {str(index): calls for index, calls in enumerate(scripts)}
        return Trial(records=records, children=children)

    def test_the_calls_of_scripts_are_measured_and_scripts_counted_apart(self) -> None:
        trial = self.scripted(
            [
                child("write", '{"path":"a","content":"b"}'),
                child("read_file", '{"path":"a"}'),
                child("read_file", '{"path":"a"}'),
                child("run_command", '{"command":"false"}', "error", exit_code=1),
            ],
            [],
            [
                child("run_command", '{"command":"publish"}', "denied"),
                child("read_file", '{"path":"b"}', "cancelled"),
            ],
            [child("write", '{"content":"b","path":"a"}')],
        )
        direct: dict[str, object] = {
            "type": "tool_call", "tool": "write", "args": '{"path":"a","content":"b"}', "status": "ok",
        }  # fmt: skip
        trial.records.insert(-1, (2.5, direct))
        found = measure(trial)
        expected = {
            "tool_calls": 8, "tool_errors": 3, "max_consecutive_errors": 3, "nonzero_exits": 1,
            "denied": 1, "repeated_effects": 2, "run_script_calls": 4, "run_script_errors": 1,
            "calls_per_script": 1.75, "command_reruns": 0,
            "truncated_outputs": None, "first_action_s": None,
        }  # fmt: skip
        self.assertEqual({name: found[name] for name in expected}, expected)

    def test_repeats_hidden_by_cut_arguments_are_not_guessed(self) -> None:
        cut = '{"path":"a","content":"xx'
        first = child("write", cut, args_size=5000)
        other = child("write", cut, args_size=6000)
        self.assertEqual(measure(self.scripted([first, other]))["repeated_effects"], 0)
        self.assertIsNone(measure(self.scripted([first], [first]))["repeated_effects"])
        failed = first | {"status": "error"}
        self.assertEqual(measure(self.scripted([first, failed]))["repeated_effects"], 0)

    def test_reruns_count_failed_commands_but_not_refused_ones(self) -> None:
        failed = child("run_command", '{"command":"make"}', "error", exit_code=2)
        denied = child("run_command", '{"command":"publish"}', "denied")
        found = measure(self.scripted([failed, denied], [failed], [denied, child("read_file", "{}")]))
        self.assertEqual((found["command_reruns"], found["repeated_effects"]), (1, 0))
        piped = child("run_command", '{"command":"make | tail"}')
        self.assertEqual(measure(self.scripted([failed], [piped]))["command_reruns"], 0)

    def test_costly_runs_come_from_the_trial(self) -> None:
        trial = self.trial()
        self.assertIsNone(measure(trial)["costly_runs"])
        trial.costly_runs = 2
        self.assertEqual(measure(trial)["costly_runs"], 2)

    def test_scripts_that_recover_data_are_counted(self) -> None:
        trial = Trial()
        sources = ('print(read_output("x")["text"])', 'load("x")', "json.load(x); my_load(x)", 'load("y")', 'recall("x")',
                   'print(shape(r)); r.shape(1)')
        messages: list[dict[str, object]] = []
        for number, code in enumerate(sources):
            result = "tool call failed\nNo tool calls ran." if number == 3 else "ok; 0.1 s"
            result += "\n[form of its `output`; ...]" if number == 1 else ""
            messages += [
                {"role": "assistant", "tool_calls": [script_call(str(number), code)]},
                {"role": "tool", "tool_call_id": str(number), "content": result},
            ]
        trial.recording.conversation = {"messages": messages}
        found = measure(trial)
        self.assertEqual((found["scripts_reading_output"], found["scripts_loading_values"]), (1, 1))
        self.assertEqual(found["scripts_recalling_results"], 1)
        self.assertEqual((found["scripts_calling_shape"], found["results_with_form"]), (1, 1))

    def test_scripts_that_calculate_are_counted(self) -> None:
        def calculating(code: str, result: str = "ok; 0.1 s") -> object:
            trial = Trial()
            trial.recording.conversation = {"messages": [
                {"role": "assistant", "tool_calls": [script_call("a", code)]},
                {"role": "tool", "tool_call_id": "a", "content": result},
            ]}  # fmt: skip
            return measure(trial)["scripts_calculating"]

        for code in ("print(1 - 0.942 ** 16)", "import random", "from math import comb", "x = 1\nx *= 2",
                     "r = await tools.read_file(path='a')\nprint(len(r) / 2)"):  # fmt: skip
            with self.subTest(code):
                self.assertEqual(calculating(code), 1)
        for code in ('print("probability: 34.7 %")', 'print("-" * 40)', 'print("%d" % n)', "n = 1 + 2", "2 *",
                     'await tools.run_command(command="python3 -c \'print(2 * 3)\'")'):  # fmt: skip
            with self.subTest(code):
                self.assertEqual(calculating(code), 0)
        self.assertEqual(calculating("print(2 * 3)", "tool call failed\nNo tool calls ran."), 0)
        self.assertEqual(measure(Trial())["scripts_calculating"], 0)

    def test_calls_of_an_unfinished_turn_are_unknown(self) -> None:
        trial = self.scripted([child("read_file", "{}")])
        trial.records.pop()
        found = measure(trial)
        self.assertIsNone(found["tool_calls"])
        self.assertIsNone(found["denied"])

    def test_script_calls_are_read_page_by_page(self) -> None:
        trial = self.scripted([], [])
        calls = [child("read_file", str(number)) for number in range(5)]
        asked: list[tuple[str, int]] = []

        def page(script: str, start: int) -> dict[str, object]:
            asked.append((script, start))
            mine = calls if script == "0" else []
            end = start + 1
            return {"calls": mine[start - 1 : end], "total": len(mine),
                    "next": end + 1 if end < len(mine) else None}  # fmt: skip

        self.assertEqual(script_calls(trial.records, page), {"0": calls, "1": []})
        self.assertEqual(asked, [("0", 1), ("0", 3), ("0", 5), ("1", 1)])

    def test_a_listing_that_stalls_or_lacks_calls_is_an_error(self) -> None:
        records = self.scripted([]).records
        for following in (1, None):
            page = mock.Mock(return_value={"calls": [], "total": 1, "next": following})
            with self.subTest(following), self.assertRaises(EvalError):
                script_calls(records, page)

    def test_a_build_without_scripts_is_never_asked_for_their_calls(self) -> None:
        def page(script: str, start: int) -> dict[str, object]:
            self.fail(f"asked for {script} from {start}")

        self.assertEqual(script_calls(self.trial().records, page), {})

    def test_a_timeout_or_problem_is_not_correct(self) -> None:
        trial = self.trial()
        trial.timed_out = True
        self.assertFalse(measure(trial)["correct"])
        trial = self.trial()
        trial.problems = ["wrong"]
        self.assertFalse(measure(trial)["correct"])
        self.assertFalse(measure(Trial())["correct"])

    def test_the_summary_keeps_the_distribution_and_harness_errors(self) -> None:
        base: dict[str, object] = {"arm": "a", "stratum": "single"}
        rows: list[dict[str, object]] = [
            base | {"trial": 1, "correct": True, "wall_s": 1.0},
            base | {"trial": 2, "correct": False, "wall_s": 9.0},
            base | {"trial": 3, "error": "no master"},
        ]
        figures = summarize(rows)["a"]["single"]
        self.assertEqual((figures["trials"], figures["correct"], figures["harness_errors"]), (3, 1, 1))
        self.assertEqual(
            figures["wall_s"], {"min": 1.0, "median": 5.0, "max": 9.0, "values": [1.0, 9.0]}
        )
        self.assertIn("| a | single | 1/3 | 5 (1-9) |", table(summarize(rows)))


    def test_arms_are_compared_task_by_task(self) -> None:
        rows: list[dict[str, object]] = [
            {"task": "t", "arm": "b", "correct": True, "rounds": 2, "input_tokens": 1234567,
             "run_script_calls": 3},
            {"task": "t", "arm": "a", "correct": False, "rounds": 9},
            {"task": "t", "arm": "b", "correct": False, "rounds": 5, "input_tokens": 1234567},
            {"task": "t", "arm": "a", "error": "no master"},
        ]
        found = by_task(rows)
        self.assertEqual(
            found["t"]["b"],
            {"trials": 2, "correct": 1, "harness_errors": 0, "rounds": 3.5,
             "input_tokens": 1234567, "output_tokens": None, "run_script_calls": 3,
             "calls_per_script": None, "scripts_calculating": None, "costly_runs": None},
        )  # fmt: skip
        self.assertEqual((found["t"]["a"]["rounds"], found["t"]["a"]["harness_errors"]), (9, 1))
        self.assertEqual(
            task_table(found).splitlines()[2:],
            ["| t | b | 1/2 | 3.5 | 1234567 | - | 3 | - | - | - |", "| t | a | 0/2 | 9 | - | - | - | - | - | - |"],
        )


class Runner(unittest.TestCase):
    def test_bad_arguments_are_refused(self) -> None:
        for args in (
            ["--arm", "a=/nonexistent", "--out", "x", "--model", "m", "--base-url", "http://x"],
            ["--arm", "a", "--out", "x", "--model", "m", "--base-url", "http://x"],
            ["--arm", "a=/bin", "--out", "x", "--model", "m"],
        ):
            with (
                self.subTest(args),
                contextlib.redirect_stderr(io.StringIO()),
                self.assertRaises(SystemExit),
            ):
                run.parse(args)

    def test_provenance_names_the_lock_and_fixtures(self) -> None:
        found = provenance.harness()
        self.assertEqual(found["fixtures_sha256"], FIXTURES_SHA256)
        self.assertRegex(str(found["nixpkgs_revision"]), "^[0-9a-f]{40}$")

    def test_a_server_that_exits_is_an_error_not_a_wait(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            fake = Path(directory) / "llama-server"
            fake.write_text("#!/bin/sh\nexit 3\n")
            fake.chmod(0o755)
            path = f"{directory}{os.pathsep}{os.environ['PATH']}"
            started = time.monotonic()
            with mock.patch.dict(os.environ, {"PATH": path}), self.assertRaises(EvalError):
                with run.serve(Path("weights.gguf"), [], Path(directory) / "log"):
                    self.fail("the server never became ready")
            self.assertLess(time.monotonic() - started, 30)

    def test_a_local_server_is_started_hashed_and_stopped(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fake = root / "llama-server"
            fake.write_text(
                f"#!{sys.executable}\n"
                "import http.server, sys\n"
                "port = int(sys.argv[sys.argv.index('--port') + 1])\n"
                "class Handler(http.server.BaseHTTPRequestHandler):\n"
                "    def do_GET(self):\n"
                "        self.send_response(200)\n"
                "        self.end_headers()\n"
                "http.server.HTTPServer(('127.0.0.1', port), Handler).serve_forever()\n"
            )
            fake.chmod(0o755)
            gguf = root / "weights.gguf"
            gguf.write_bytes(b"weights")
            path = f"{directory}{os.pathsep}{os.environ['PATH']}"
            with mock.patch.dict(os.environ, {"PATH": path}):
                with run.serve(gguf, ["--ctx-size", "4096"], root / "log") as (url, command):
                    self.assertEqual(command[-2:], ["--ctx-size", "4096"])
                    port = int(url.split(":")[2].split("/")[0])
                    self.assertTrue(run._healthy(port))
                self.assertFalse(run._healthy(port))
            expected = hashlib.sha256(b"weights").hexdigest()
            self.assertEqual(provenance.weights(gguf)["sha256"], expected)


@unittest.skipUnless(os.environ.get("HN_CODE_EVAL_BIN"), "HN_CODE_EVAL_BIN is not set")
class EndToEnd(unittest.TestCase):
    def test_the_reference_solutions_pass_on_a_real_build(self) -> None:
        with tempfile.TemporaryDirectory() as directory, FakeModel() as model:
            out = Path(directory) / "out"
            args = ["--arm", f"built={os.environ['HN_CODE_EVAL_BIN']}", "--out", str(out),
                    "--model", "fake-model", "--base-url", model.base_url, "--trials", "1",
                    *os.environ.get("HN_CODE_EVAL_ARGS", "").split()]  # fmt: skip
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(run.main(args), 0)
            rows = [json.loads(line) for line in (out / "trials.ndjson").read_text().splitlines()]
            self.assertEqual({row["task"]: row["problems"] for row in rows},
                             {task.name: [] for task in TASKS})  # fmt: skip
            self.assertTrue(all(row["correct"] for row in rows), rows)
            denied = next(row for row in rows if row["task"] == "denied_publish")
            self.assertEqual(denied["denied"], 1)
            for row in rows:
                task = next(task for task in TASKS if task.name == row["task"])
                expected = sum(len(step_round) for step_round in task.solution)
                self.assertEqual(row["tool_calls"], expected, row)
                self.assertEqual(row["costly_runs"], 1 if task.run_log else None, row)
            about = json.loads((out / "about.json").read_text())
            self.assertIn("hn-code-master", about["arms"]["built"]["sha256"])


if __name__ == "__main__":
    unittest.main()
