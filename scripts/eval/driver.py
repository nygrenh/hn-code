"""Runs one task on one hn-code build, in a private directory with its own master."""

from __future__ import annotations

import json
import os
import shutil
import signal
import subprocess
import tempfile
import threading
import time
from collections.abc import Callable, Sequence
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from scripts.eval.proxy import Recording, RecordingProxy
from scripts.eval.tasks import Task, problems, write_fixture

COMMAND_TIMEOUT_S = 60.0
START_TIMEOUT_S = 60.0
STOP_TIMEOUT_S = 60.0
POLL_S = 0.05
# How long a stopped turn gets to report its last calls.
SETTLE_TIMEOUT_S = 15.0
SCRIPT_TOOL = "run_script"
# Commands a model runs get only these from the caller.
INHERITED = ("PATH", "LANG", "LC_ALL", "TERM")


class EvalError(Exception):
    """The harness or the build failed, not the model."""


@dataclass(frozen=True)
class Model:
    provider: str
    name: str
    base_url: str
    api_key_file: Path | None
    # Flags of `hn-code profiles add`, such as `--temperature-milli 0`.
    profile_flags: tuple[str, ...] = ()


@dataclass
class Trial:
    records: list[tuple[float, dict[str, object]]] = field(default_factory=list)
    recording: Recording = field(default_factory=Recording)
    sent: float = 0.0
    timed_out: bool = False
    steered: bool = False
    problems: list[str] = field(default_factory=list)
    answer: str = ""
    # Runs of the task's costly command, for a task that logs them.
    costly_runs: int | None = None
    # The calls each script made, in the order it made them, by the script's tool call id.
    children: dict[str, list[dict[str, object]]] = field(default_factory=dict)


def run_trial(bin_dir: Path, task: Task, model: Model, keep: Path, sandbox: bool) -> Trial:
    """Everything the trial produced, also left in `keep` for later analysis.

    Raises EvalError when the build cannot run the task at all.
    """
    # The master's admin socket path has a length limit, so not below a deep TMPDIR.
    root = Path(tempfile.mkdtemp(prefix="hneval-", dir="/tmp"))
    keep.mkdir(parents=True)
    trial = Trial()
    try:
        with RecordingProxy(model.base_url) as proxy:
            trial.recording = proxy.recording
            _Session(bin_dir, task, model, root, sandbox, proxy.base_url).run(trial)
        if task.run_log is not None:
            log = root / "work" / task.run_log
            trial.costly_runs = len(log.read_bytes().splitlines()) if log.exists() else 0
        trial.problems = problems(task, root / "work", trial.answer)
        return trial
    finally:
        _save(trial, root, keep)
        shutil.rmtree(root, ignore_errors=True)


def _save(trial: Trial, root: Path, keep: Path) -> None:
    with (keep / "records.ndjson").open("w", encoding="utf-8") as out:
        for at, record in trial.records:
            out.write(json.dumps({"at_s": round(at - trial.sent, 3), **record}) + "\n")
    (keep / "conversation.json").write_text(json.dumps(trial.recording.conversation, indent=1))
    (keep / "script_calls.json").write_text(json.dumps(trial.children, indent=1))
    log = root / "master.log"
    if log.exists():
        shutil.copy(log, keep / "master.log")


class _Session:
    def __init__(
        self, bin_dir: Path, task: Task, model: Model, root: Path, sandbox: bool, base_url: str
    ) -> None:
        self.bin_dir = bin_dir
        self.task = task
        self.model = model
        self.root = root
        self.sandbox = sandbox
        self.base_url = base_url
        self.work = root / "work"
        self.env = {name: os.environ[name] for name in INHERITED if name in os.environ}
        self.env |= {
            "HOME": str(root / "home"),
            "TMPDIR": str(root / "tmp"),
            "HN_CODE_DATA_DIR": str(root / "data"),
            "HN_CODE_CONFIG_DIR": str(root / "config"),
            "HN_CODE_LISTEN": "127.0.0.1:0",
        }

    def run(self, trial: Trial) -> None:
        for name in ("home", "tmp", "work"):
            (self.root / name).mkdir()
        write_fixture(self.task, self.work)
        self._git("init", "-q", "-b", "main")
        self._git("add", "-A")
        self._git("commit", "-q", "-m", "fixture")
        with (self.root / "master.log").open("wb") as log:
            master = subprocess.Popen(
                [*self._confine(), str(self.bin_dir / "hn-code-master"), "serve"],
                cwd=self.root,
                env=self.env,
                stdin=subprocess.DEVNULL,
                stdout=log,
                stderr=log,
                start_new_session=True,
            )
            try:
                self._wait_ready(master)
                self._drive(trial)
            finally:
                self._stop(master)

    def _confine(self) -> list[str]:
        """Model-written commands may write only below the trial's own directory."""
        if not self.sandbox:
            return []
        root = str(self.root)
        return [
            "bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc",
            "--bind", root, root, "--die-with-parent", "--",
        ]  # fmt: skip

    def _wait_ready(self, master: subprocess.Popen[bytes]) -> None:
        deadline = time.monotonic() + START_TIMEOUT_S
        while not (self.root / "data" / "admin.sock").exists():
            if master.poll() is not None or time.monotonic() > deadline:
                log = (self.root / "master.log").read_text(errors="replace")
                raise EvalError(f"the master did not start:\n{log[-2000:]}")
            time.sleep(POLL_S)

    def _stop(self, master: subprocess.Popen[bytes]) -> None:
        try:
            self._run("hn-code-master", "stop", "--timeout-ms", str(int(STOP_TIMEOUT_S * 1000)))
            master.wait(timeout=STOP_TIMEOUT_S)
        except (EvalError, subprocess.TimeoutExpired):
            pass
        finally:
            # Also a bwrap that outlived its master.
            if master.poll() is None:
                os.killpg(master.pid, signal.SIGKILL)
                master.wait()

    def _drive(self, trial: Trial) -> None:
        link = self._run("hn-code-master", "invite")
        self._run("hn-code", "masters", "add", "--device-name", "eval", stdin=link)
        profile = self._add_profile()
        commands = "ask" if self.task.deny_reason is not None else "allow"
        self._run(
            "hn-code", "defaults", "set", "--mode", "agent", "--profile", profile,
            "--edit", "allow", "--commands", commands,
        )  # fmt: skip
        project = self._json("projects", "add", "eval", str(self.work), key="project")
        session = self._json(
            "sessions", "new", "--project", project, "--title", self.task.name, key="session"
        )
        follower = subprocess.Popen(
            [str(self.bin_dir / "hn-code"), "--json", "follow", "--session", session, "--stream"],
            env=self.env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
        )
        reader = threading.Thread(target=_read_records, args=(follower, trial), daemon=True)
        reader.start()
        try:
            trial.sent = time.monotonic()
            self._run("hn-code", "send", "--session", session, "-", stdin=self.task.prompt)
            self._supervise(trial, follower, session)
        finally:
            follower.terminate()
            try:
                follower.wait(timeout=10)
            except subprocess.TimeoutExpired:
                follower.kill()
                follower.wait()
            reader.join(timeout=10)
            if follower.stdout is not None:
                follower.stdout.close()
        trial.children = script_calls(
            trial.records,
            lambda script, start: json.loads(
                self._run(
                    "hn-code", "--json", "calls", "--session", session, script, "--from", str(start)
                )
            ),
        )

    def _add_profile(self) -> str:
        key = self.model.api_key_file
        self._run(
            "hn-code", "profiles", "add", "eval",
            "--provider", self.model.provider,
            "--model", self.model.name,
            "--base-url", self.base_url,
            *self.model.profile_flags,
            *([] if key else ["--no-secret"]),
            stdin=key.read_text().strip() if key else None,
        )  # fmt: skip
        return "eval"

    def _supervise(self, trial: Trial, follower: subprocess.Popen[bytes], session: str) -> None:
        """Denies, steers and enforces the deadline until the turn ends."""
        deadline = trial.sent + self.task.timeout_s
        denied: set[str] = set()
        seen = 0
        while True:
            while seen < len(trial.records):
                record = trial.records[seen][1]
                seen += 1
                if record.get("type") == "turn_finished":
                    # A steer that arrived too late runs as a second turn.
                    if not trial.steered or self._idle(session):
                        trial.answer = _answer(trial.records)
                        return
                approval = record.get("approval")
                if record.get("type") == "approval_requested" and isinstance(approval, str):
                    if approval not in denied:
                        denied.add(approval)
                        reason = self.task.deny_reason or "not allowed in this evaluation"
                        self._run("hn-code", "deny", session, approval, "--reason", reason)
            if (
                self.task.steer is not None
                and self.task.steer_when is not None
                and not trial.steered
                and (self.work / self.task.steer_when).exists()
            ):
                trial.steered = True
                self._run(
                    "hn-code", "send", "--session", session, "--steer", "-", stdin=self.task.steer
                )
            if time.monotonic() > deadline:
                trial.timed_out = True
                self._run("hn-code", "stop", "--session", session, "--all")
                self._settle(trial)
                return
            if follower.poll() is not None and seen == len(trial.records):
                raise EvalError(f"`hn-code follow` ended early with {follower.returncode}")
            time.sleep(POLL_S)

    def _settle(self, trial: Trial) -> None:
        """Waits, within a limit, for the records of a stopped turn."""
        deadline = time.monotonic() + SETTLE_TIMEOUT_S
        while unfinished(trial.records) and time.monotonic() < deadline:
            time.sleep(POLL_S)

    def _idle(self, session: str) -> bool:
        shown = json.loads(self._run("hn-code", "--json", "sessions", "show", session))
        return shown["session"]["status"] not in ("queued", "running", "awaiting_approval")

    def _json(self, *args: str, key: str) -> str:
        return str(json.loads(self._run("hn-code", "--json", *args))[key]["id"])

    def _git(self, *args: str) -> None:
        identity = ["-c", "user.name=eval", "-c", "user.email=eval@example.invalid"]
        self._check(["git", *identity, *args], None)

    def _run(self, program: str, *args: str, stdin: str | None = None) -> str:
        return self._check([str(self.bin_dir / program), *args], stdin)

    def _check(self, command: Sequence[str], stdin: str | None) -> str:
        try:
            result = subprocess.run(
                command,
                cwd=self.work,
                env=self.env,
                input=stdin if stdin is not None else "",
                capture_output=True,
                text=True,
                timeout=COMMAND_TIMEOUT_S,
                check=False,
            )
        except subprocess.TimeoutExpired as error:
            raise EvalError(f"{' '.join(command[:4])} timed out") from error
        if result.returncode != 0:
            raise EvalError(f"{' '.join(command[:4])} failed: {result.stderr.strip()[-2000:]}")
        return result.stdout


def _read_records(follower: subprocess.Popen[bytes], trial: Trial) -> None:
    assert follower.stdout is not None
    for line in follower.stdout:
        try:
            record = json.loads(line)
        except ValueError:
            continue
        if isinstance(record, dict):
            trial.records.append((time.monotonic(), record))


def unfinished(records: Sequence[tuple[float, dict[str, object]]]) -> bool:
    """Whether a turn started and has not reported its end."""
    kinds = [record.get("type") for _, record in list(records)]
    return kinds.count("turn_started") > kinds.count("turn_finished")


def script_calls(
    records: Sequence[tuple[float, dict[str, object]]],
    page: Callable[[str, int], dict[str, Any]],
) -> dict[str, list[dict[str, object]]]:
    """Every call of every script in `records`; `page` reads one script's calls from a 1-based one.

    Reads nothing without a script: older builds have no command for it.
    """
    found: dict[str, list[dict[str, object]]] = {}
    for _, record in records:
        if record.get("type") != "tool_call" or record.get("tool") != SCRIPT_TOOL:
            continue
        script = str(record["tool_call"])
        calls: list[dict[str, object]] = []
        start: int | None = 1
        while start is not None:
            listed = page(script, start)
            calls += listed["calls"]
            following = listed["next"]
            if following is not None and following <= start:
                raise EvalError(f"the calls of script {script} do not advance past {start}")
            start = following
        if len(calls) != listed["total"]:
            raise EvalError(f"script {script} lists {len(calls)} of {listed['total']} calls")
        found[script] = calls
    return found


def _answer(records: Sequence[tuple[float, dict[str, object]]]) -> str:
    """The last text the assistant finished."""
    texts = [
        str(record["text"])
        for _, record in records
        if record.get("type") == "block" and record.get("kind") == "text"
    ]
    return texts[-1] if texts else ""
