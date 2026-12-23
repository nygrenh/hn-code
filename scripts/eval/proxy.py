"""Loopback proxy in front of the model endpoint: times each call and keeps what the model saw."""

from __future__ import annotations

import http.client
import json
import threading
import time
from dataclasses import dataclass, field
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from types import TracebackType
from urllib.parse import urlsplit

# One stalled model read, not the whole call.
READ_TIMEOUT_S = 600.0
_HOP_HEADERS = frozenset({"connection", "content-length", "host", "transfer-encoding", "accept-encoding"})


@dataclass
class ModelCall:
    started: float
    request_bytes: int
    status: int | None = None
    first_byte: float | None = None
    ended: float | None = None


@dataclass
class Recording:
    """Headers are never recorded, so no credential reaches a report."""

    calls: list[ModelCall] = field(default_factory=list)
    # The request with the longest history: the whole conversation of the trial.
    conversation: dict[str, object] = field(default_factory=dict)


class RecordingProxy:
    """Forwards `/v1/...` to `upstream`, whose URL may or may not end in `/v1`."""

    def __init__(self, upstream: str) -> None:
        self.recording = Recording()
        self._lock = threading.Lock()
        self._upstream = urlsplit(upstream.rstrip("/").removesuffix("/v1"))
        if self._upstream.scheme not in ("http", "https") or self._upstream.hostname is None:
            raise ValueError(f"not an HTTP(S) model endpoint: {upstream}")
        self._server = ThreadingHTTPServer(("127.0.0.1", 0), self._handler())
        self._server.daemon_threads = True
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)

    @property
    def base_url(self) -> str:
        return f"http://127.0.0.1:{self._server.server_address[1]}/v1"

    def __enter__(self) -> RecordingProxy:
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

    def _connect(self) -> http.client.HTTPConnection:
        host = self._upstream.hostname or ""
        kind = (
            http.client.HTTPSConnection
            if self._upstream.scheme == "https"
            else http.client.HTTPConnection
        )
        return kind(host, self._upstream.port, timeout=READ_TIMEOUT_S)

    def _record(self, body: bytes) -> ModelCall:
        call = ModelCall(started=time.monotonic(), request_bytes=len(body))
        try:
            request = json.loads(body)
        except ValueError:
            request = None
        with self._lock:
            self.recording.calls.append(call)
            if isinstance(request, dict) and _history(request) >= _history(
                self.recording.conversation
            ):
                self.recording.conversation = request
        return call

    def _handler(self) -> type[BaseHTTPRequestHandler]:
        proxy = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, format: str, *args: object) -> None:
                pass

            def do_GET(self) -> None:
                self._forward(None, None)

            def do_POST(self) -> None:
                body = self.rfile.read(int(self.headers.get("content-length", "0")))
                chat = self.path.endswith("/chat/completions")
                self._forward(body, proxy._record(body) if chat else None)

            def _forward(self, body: bytes | None, call: ModelCall | None) -> None:
                self.close_connection = True
                connection = proxy._connect()
                try:
                    headers = {
                        name: value
                        for name, value in self.headers.items()
                        if name.lower() not in _HOP_HEADERS
                    }
                    connection.request(
                        self.command, proxy._upstream.path + self.path, body=body, headers=headers
                    )
                    response = connection.getresponse()
                    if call is not None:
                        call.status = response.status
                    self.send_response(response.status)
                    for name, value in response.getheaders():
                        if name.lower() not in _HOP_HEADERS:
                            self.send_header(name, value)
                    self.send_header("connection", "close")
                    self.end_headers()
                    while chunk := response.read1(65536):
                        if call is not None and call.first_byte is None:
                            call.first_byte = time.monotonic()
                        self.wfile.write(chunk)
                        self.wfile.flush()
                except (OSError, http.client.HTTPException):
                    # The closed connection is the client's error; a missing status records it.
                    pass
                finally:
                    if call is not None:
                        call.ended = time.monotonic()
                    connection.close()

        return Handler


def _history(request: dict[str, object]) -> int:
    messages = request.get("messages")
    return len(messages) if isinstance(messages, list) else -1
