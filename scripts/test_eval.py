"""Tests of the evaluation harness against a fake model; no model is measured here.

The end-to-end test needs built binaries: set HN_CODE_EVAL_BIN to their directory.
"""

from __future__ import annotations

import contextlib
import hashlib
import io
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.request
from pathlib import Path
from unittest import mock

from scripts.eval import provenance, run
from scripts.eval.driver import EvalError, Trial, script_calls
from scripts.eval.fake_model import FakeModel, reply, script
from scripts.eval.metrics import measure, summarize, table
from scripts.eval.proxy import ModelCall, RecordingProxy
from scripts.eval.tasks import (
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
            "truncated_outputs": 0, "run_script_calls": 0,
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
                steps = sum(len(step_round) for step_round in task.solution)
                self.assertEqual(row["tool_calls"], steps, row)
            about = json.loads((out / "about.json").read_text())
            self.assertIn("hn-code-master", about["arms"]["built"]["sha256"])


if __name__ == "__main__":
    unittest.main()
