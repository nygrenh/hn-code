"""Drives `hn-code setup` on a pseudo-terminal: the real local-master start path, and cancelling."""
import errno
import fcntl
import os
import pty
import re
import select
import struct
import sys
import termios
import time

mode, binary, config, data_dir, repo = sys.argv[1:6]
ESCAPES = re.compile(rb"\x1b\[[0-9;?]*[A-Za-z]")
secret = b"pty-secret-must-stay-hidden"


class Session:
    def __init__(self, args):
        pid, fd = pty.fork()
        if pid == 0:
            fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
            # Bare `hn-code` and the project step start from the repository we are in.
            os.chdir(repo)
            os.environ.update(
                HN_CODE_CONFIG_DIR=config,
                HN_CODE_DATA_DIR=data_dir,
                TERM="xterm-256color",
                HN_CODE_LOG="warn",
                HN_CODE_TIMEOUT="30",
            )
            os.execv(binary, [binary, *args])
        self.pid, self.fd = pid, fd
        self.output = b""
        self.seen = 0

    def pump(self, wait=0.1):
        if select.select([self.fd], [], [], wait)[0]:
            try:
                self.output += os.read(self.fd, 65536)
            except OSError as error:
                if error.errno != errno.EIO:
                    raise

    def text(self):
        return ESCAPES.sub(b"", self.output)

    def expect(self, anchor, bound=60):
        """Waits until `anchor` shows up in output drawn after the last send."""
        deadline = time.monotonic() + bound
        while True:
            fresh = ESCAPES.sub(b"", self.output[self.seen:])
            if anchor in fresh:
                return
            assert time.monotonic() < deadline, ("timed out waiting for", anchor, fresh[-600:])
            self.pump()

    def send(self, data):
        self.seen = len(self.output)
        os.write(self.fd, data)

    def step(self, anchor, keys, bound=60):
        self.expect(anchor, bound)
        for key in keys:
            self.send(key)
            time.sleep(0.05)

    def finish(self, expected):
        deadline = time.monotonic() + 30
        status = None
        while status is None:
            assert time.monotonic() < deadline, ("did not exit", self.text()[-600:])
            self.pump()
            found, value = os.waitpid(self.pid, os.WNOHANG)
            if found:
                status = value
        assert os.waitstatus_to_exitcode(status) == expected, (status, self.text()[-800:])
        assert secret not in self.output, "a secret was echoed"
        attrs = termios.tcgetattr(self.fd)[3]
        assert attrs & termios.ECHO and attrs & termios.ICANON, "terminal modes not restored"
        assert b"\x1b[?1049l" in self.output, "alternate screen was not left"
        os.close(self.fd)
        return self.text()


ENTER, ESC, DOWN, CTRL_C = b"\r", b"\x1b", b"\x1b[B", b"\x03"

if mode == "cancel":
    session = Session(["setup"])
    session.step(b"Which hn-code server", [CTRL_C])
    session.step(b"Cancel this setup?", [b"y"])
    text = session.finish(130)
    assert b"Nothing has been changed yet." in text, text[-600:]
    assert not os.path.exists(data_dir), "cancelling started a server"
elif mode == "resume":
    # A registered master with no model, project or session: bare `hn-code` offers setup.
    session = Session([])
    session.step(b"Which hn-code server", [CTRL_C])
    session.step(b"Cancel this setup?", [b"y"])
    text = session.finish(130)
    assert b"Set up hn-code" in text, text[-600:]
elif mode == "stopped":
    # `hn-code master stop`, then bare `hn-code`: setup offers to start the server.
    session = Session([])
    session.step(b"Which hn-code server", [ENTER])
    session.step(b"Start the hn-code server?", [CTRL_C])
    session.step(b"Cancel this setup?", [b"y"])
    session.finish(130)
elif mode == "topic":
    # The per-topic wizards honour HN_CODE_DATA_DIR: a running master is not "stopped".
    session = Session(["profiles", "setup"])
    session.step(b"Where do the models come from", [CTRL_C])
    session.step(b"Cancel this setup?", [b"y"])
    text = session.finish(130)
    assert b"Start the hn-code server?" not in text, text[-600:]
elif mode == "local":
    session = Session(["setup"])
    session.step(b"Which hn-code server", [ENTER])
    session.step(b"Name this device", [ENTER], bound=90)
    session.step(b"Where do the models come from", [DOWN, ENTER])
    session.step(b"Server address", [b"http://127.0.0.1:9/v1", ENTER])
    session.step(b"Model id", [b"test-model", ENTER])
    session.step(b"How much should the model think?", [ENTER])
    session.step(b"Name this model setup", [ENTER])
    session.step(b"API key", [ENTER])
    # The folder defaults to the repository the wizard runs in.
    session.step(b"Where is the project?", [ENTER])
    assert repo.encode() in session.text(), "the project folder was not prefilled"
    session.step(b"Name the project", [ENTER])
    session.step(b"How should hn-code work?", [ENTER])
    session.step(b"Name this session", [ENTER])
    session.step(b"Check your choices", [ENTER])
    session.step(b"hn-code is ready", [ENTER], bound=90)
    text = session.finish(0)
    assert b"model" in text
else:
    raise SystemExit(f"unknown mode {mode}")
