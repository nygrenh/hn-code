"""A fake OpenAI-compatible endpoint that plays each task's reference solution.

It answers with direct tool calls, or with one `run_script` call per round when that is the
only tool offered. Tests of the harness use it; it measures no model.
"""

from __future__ import annotations

import argparse
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from types import TracebackType

from scripts.eval.tasks import TASKS, Step, Task

MODEL = "fake-model"


def script(steps: tuple[Step, ...]) -> str:
    """One round as a script; `repr` of these values is valid Python source."""
    calls = []
    for tool, args in steps:
        keywords = ", ".join(f"{name}={value!r}" for name, value in args.items())
        calls.append(f"print(await tools.{tool}({keywords}))")
    return "\n".join(calls) + "\n"


def reply(request: dict[str, object]) -> tuple[list[Step], str]:
    """The calls, or else the answer, for the round this request has reached."""
    messages = request["messages"]
    assert isinstance(messages, list)
    task = _task(messages)
    turn = sum(message.get("role") == "assistant" for message in messages)
    tools = request.get("tools")
    names = [tool["function"]["name"] for tool in tools] if isinstance(tools, list) else []
    # Title requests offer no tools.
    if task is None or not names:
        return [], "Untitled"
    if turn >= len(task.solution):
        return [], task.answer
    steps = task.solution[turn]
    if names == ["run_script"]:
        return [("run_script", {"code": script(steps)})], ""
    return list(steps), ""


def _task(messages: list[dict[str, object]]) -> Task | None:
    texts = [str(message.get("content")) for message in messages if message.get("role") == "user"]
    return next((task for task in TASKS if any(task.prompt in text for text in texts)), None)


def _events(request: dict[str, object]) -> list[dict[str, object]]:
    calls, answer = reply(request)
    delta: dict[str, object] = {"role": "assistant"}
    if calls:
        history = request["messages"]
        assert isinstance(history, list)
        delta["tool_calls"] = [
            {
                "index": index,
                "id": f"call_{len(history)}_{index}",
                "type": "function",
                "function": {"name": name, "arguments": json.dumps(args)},
            }
            for index, (name, args) in enumerate(calls)
        ]
    else:
        delta["content"] = answer
    reason = "tool_calls" if calls else "stop"
    size = len(json.dumps(request))
    return [
        {"choices": [{"index": 0, "delta": delta, "finish_reason": None}]},
        {"choices": [{"index": 0, "delta": {}, "finish_reason": reason}]},
        {
            "choices": [],
            "usage": {
                "prompt_tokens": size // 4,
                "completion_tokens": len(json.dumps(delta)) // 4,
                "total_tokens": (size + len(json.dumps(delta))) // 4,
            },
        },
    ]


class _Handler(BaseHTTPRequestHandler):
    def log_message(self, format: str, *args: object) -> None:
        pass

    def do_GET(self) -> None:
        if self.path.endswith("/models"):
            self._send(200, "application/json", {"object": "list", "data": [{"id": MODEL}]})
        else:
            self._send(404, "application/json", {"error": {"message": "not found"}})

    def do_POST(self) -> None:
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        body = "".join(f"data: {json.dumps(event)}\n\n" for event in _events(request))
        self._send(200, "text/event-stream", body + "data: [DONE]\n\n")

    def _send(self, status: int, kind: str, body: object) -> None:
        data = (body if isinstance(body, str) else json.dumps(body)).encode()
        self.send_response(status)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


class FakeModel:
    """Serves on loopback while the context is open."""

    def __init__(self, port: int = 0) -> None:
        self._server = ThreadingHTTPServer(("127.0.0.1", port), _Handler)
        self._server.daemon_threads = True
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)

    @property
    def base_url(self) -> str:
        return f"http://127.0.0.1:{self._server.server_address[1]}/v1"

    def __enter__(self) -> FakeModel:
        self._thread.start()
        return self

    def __exit__(
        self,
        _type: type[BaseException] | None,
        _value: BaseException | None,
        _trace: TracebackType | None,
    ) -> None:
        self._server.shutdown()
        self._server.server_close()
        self._thread.join(timeout=5)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=0)
    with FakeModel(parser.parse_args().port) as model:
        print(model.base_url, flush=True)
        threading.Event().wait()


if __name__ == "__main__":
    main()
