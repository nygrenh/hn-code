"""Evaluates hn-code builds on the pinned tasks. Informational: there is no pass mark.

Run from the repository root inside `nix develop .#eval`; see docs/evaluation.md.
"""

from __future__ import annotations

import argparse
import contextlib
import json
import socket
import subprocess
import sys
import time
import urllib.request
from collections.abc import Iterator, Sequence
from pathlib import Path

from scripts.eval import provenance
from scripts.eval.driver import EvalError, Model, run_trial
from scripts.eval.metrics import by_task, measure, summarize, table, task_table
from scripts.eval.tasks import STRATA, TASKS

LOAD_TIMEOUT_S = 900.0


def parse(argv: Sequence[str] | None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--arm", action="append", required=True, metavar="NAME=BIN_DIR",
        help="a build to evaluate; repeat to compare builds",
    )  # fmt: skip
    parser.add_argument("--out", type=Path, required=True, help="new directory for the results")
    parser.add_argument("--model", required=True, help="model id sent to the endpoint")
    parser.add_argument("--provider", choices=("openai", "openrouter"), default="openai")
    parser.add_argument("--base-url", help="a running endpoint; without it --gguf is served")
    parser.add_argument("--gguf", type=Path, help="weights: hashed, and served without --base-url")
    parser.add_argument(
        "--llama-arg", action="append", default=[], help="extra llama-server argument"
    )
    parser.add_argument("--api-key-file", type=Path, help="file with the endpoint's API key")
    parser.add_argument(
        "--profile-flag", action="append", default=[],
        help="extra `hn-code profiles add` argument, as --profile-flag=--temperature-milli",
    )  # fmt: skip
    parser.add_argument("--trials", type=int, default=5)
    parser.add_argument("--stratum", action="append", choices=STRATA)
    parser.add_argument("--task", action="append", choices=[task.name for task in TASKS])
    parser.add_argument(
        "--no-sandbox", action="store_true",
        help="let commands written by the model write anywhere you can",
    )  # fmt: skip
    args = parser.parse_args(argv)
    if args.base_url is None and args.gguf is None:
        parser.error("give --base-url or --gguf")
    if args.trials < 1:
        parser.error("--trials must be positive")
    arms = {}
    for text in args.arm:
        name, _, path = text.partition("=")
        if not name or not path or name in arms:
            parser.error(f"--arm {text}: expected a new NAME=BIN_DIR")
        arms[name] = Path(path).resolve()
        for binary in ("hn-code-master", "hn-code"):
            if not (arms[name] / binary).is_file():
                parser.error(f"--arm {name}: {arms[name] / binary} is missing")
    args.arms = arms
    return args


@contextlib.contextmanager
def serve(gguf: Path, extra: Sequence[str], log: Path) -> Iterator[tuple[str, list[str]]]:
    """Runs llama-server on loopback and yields its URL and command once it is loaded."""
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
    # --jinja: tool calls need the model's own chat template.
    command = ["llama-server", "--model", str(gguf), "--host", "127.0.0.1", "--port", str(port),
               "--jinja", *extra]  # fmt: skip
    with log.open("wb") as out:
        process = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=out, stderr=out)
        try:
            deadline = time.monotonic() + LOAD_TIMEOUT_S
            while not _healthy(port):
                if process.poll() is not None or time.monotonic() > deadline:
                    raise EvalError(f"llama-server did not become ready; see {log}")
                time.sleep(0.5)
            yield f"http://127.0.0.1:{port}/v1", command
        finally:
            process.terminate()
            try:
                process.wait(timeout=30)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def _healthy(port: int) -> bool:
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=5) as response:
            return bool(response.status == 200)
    except OSError:
        return False


def evaluate(args: argparse.Namespace, base_url: str, command: list[str] | None) -> int:
    """Runs every trial and writes the report; returns how many trials the harness failed."""
    out: Path = args.out
    model = Model(
        provider=args.provider,
        name=args.model,
        base_url=base_url,
        api_key_file=args.api_key_file,
        profile_flags=tuple(args.profile_flag),
    )
    tasks = [
        task
        for task in TASKS
        if (not args.stratum or task.stratum in args.stratum)
        and (not args.task or task.name in args.task)
    ]
    about = {
        "harness": provenance.harness(),
        "arms": {name: provenance.arm(path) for name, path in args.arms.items()},
        "model": {
            "name": model.name,
            "provider": model.provider,
            "profile_flags": model.profile_flags,
            "weights": provenance.weights(args.gguf) if args.gguf else None,
        },
        "server": {
            "command": command,
            "llama_version": provenance.llama_version() if command else None,
            "props": provenance.server(base_url),
        },
        "trials": args.trials,
        "tasks": [task.name for task in tasks],
        "sandbox": not args.no_sandbox,
    }
    (out / "about.json").write_text(json.dumps(about, indent=2) + "\n")
    rows: list[dict[str, object]] = []
    with (out / "trials.ndjson").open("w", encoding="utf-8") as results:
        # Arms alternate, so drift in the server or machine reaches all of them.
        for trial in range(1, args.trials + 1):
            for task in tasks:
                for arm, bin_dir in args.arms.items():
                    row: dict[str, object] = {
                        "arm": arm, "stratum": task.stratum, "task": task.name, "trial": trial,
                    }  # fmt: skip
                    keep = out / arm / task.name / str(trial)
                    try:
                        row |= measure(run_trial(bin_dir, task, model, keep, not args.no_sandbox))
                    except EvalError as error:
                        row["error"] = str(error)
                    rows.append(row)
                    results.write(json.dumps(row) + "\n")
                    results.flush()
                    state = row.get("error") or ("ok" if row["correct"] else row["problems"])
                    print(f"{arm} {task.name} {trial}: {state}", file=sys.stderr)
    summary = summarize(rows)
    (out / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    tasks_by_arm = by_task(rows)
    (out / "tasks.json").write_text(json.dumps(tasks_by_arm, indent=2) + "\n")
    report = f"{table(summary)}\n{task_table(tasks_by_arm)}"
    (out / "summary.md").write_text(report)
    print(report, end="")
    return sum("error" in row for row in rows)


def main(argv: Sequence[str] | None = None) -> int:
    args = parse(argv)
    args.out.mkdir(parents=True)
    try:
        if args.base_url is not None:
            return 1 if evaluate(args, args.base_url, None) else 0
        with serve(args.gguf, args.llama_arg, args.out / "llama-server.log") as (url, command):
            return 1 if evaluate(args, url, command) else 0
    except EvalError as error:
        print(f"eval: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
