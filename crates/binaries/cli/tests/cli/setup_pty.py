"""Local terminal regression for wizard reader ownership and terminal cleanup."""
import errno
import os
import pty
import select
import signal
import sys
import termios
import time

binary, config = sys.argv[1:]
secret = b"wizard-secret-must-stay-hidden"


def wizard(args, answers, expected):
    pid, fd = pty.fork()
    if pid == 0:
        os.environ.update(TAU_CONFIG_DIR=config, TERM="xterm-256color", TAU_LOG="warn")
        os.execv(binary, [binary, *args])
    output = b""
    status = None
    deadline = time.monotonic() + 10
    try:
        for prompt, answer in answers:
            while prompt not in output:
                assert time.monotonic() < deadline, ("prompt timed out", prompt, output)
                if select.select([fd], [], [], 0.1)[0]:
                    output += os.read(fd, 65536)
            # The child must have disabled echo before advertising a hidden input.
            assert not termios.tcgetattr(fd)[3] & termios.ECHO
            if answer is None:
                os.kill(pid, signal.SIGINT)
            else:
                os.write(fd, answer if answer == b"\x1b" else answer + b"\r")
        while status is None:
            assert time.monotonic() < deadline, ("wizard timed out", output)
            if select.select([fd], [], [], 0.1)[0]:
                try:
                    output += os.read(fd, 65536)
                except OSError as error:
                    if error.errno != errno.EIO:
                        raise
            found, value = os.waitpid(pid, os.WNOHANG)
            if found:
                status = value
        assert os.waitstatus_to_exitcode(status) == expected, output
        assert secret not in output, "secret was echoed"
        assert termios.tcgetattr(fd)[3] & termios.ECHO, "terminal echo was not restored"
        assert termios.tcgetattr(fd)[3] & termios.ICANON, "terminal canonical mode was not restored"
    finally:
        if status is None:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        os.close(fd)


wizard(["setup"], [
    (b"Choice [1/2]: ", b"2"),
    (b"Master label (Enter for default): ", b"pty-test"),
    (b"Invite URI (hidden): ", b"\x1b"),
], 130)
wizard(["setup"], [
    (b"Choice [1/2]: ", b"2"),
    (b"Master label (Enter for default): ", None),
], 130)
wizard(["profiles", "setup"], [
    (b"Provider: 1. OpenAI  2. OpenRouter [1/2]: ", b"1"),
    (b"Profile name: ", b"pty-profile"),
    (b"Base URL (Enter for provider default): ", b""),
    (b"Model id: ", b"pty-model"),
    (b"Authentication: 1. API key  2. No key [1/2]: ", b"1"),
    (b"API key (hidden): ", secret),
    (b"Save profile? [y/N]: ", b"n"),
], 0)
assert not os.path.exists(config), "declining a profile started persistence"
