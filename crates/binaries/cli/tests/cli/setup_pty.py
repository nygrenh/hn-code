"""Local terminal regression for wizard reader ownership and terminal cleanup."""
import errno
import os
import pty
import select
import signal
import sys
import termios
import time

binary, config = sys.argv[1:3]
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
        return output
    finally:
        if status is None:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        os.close(fd)


if len(sys.argv) > 3:
    output = wizard(["profiles", "setup"], [
        (b"Provider: 1. OpenAI  2. OpenRouter [1/2]: ", b"1"),
        (b"Profile name: ", b"reasoning-off"),
        (b"Base URL (Enter for provider default): ", b""),
        (b"Model id: ", b"pty-model"),
        (b"Choose reasoning", b"2"),
        (b"Authentication: 1. API key  2. No key [1/2]: ", b"2"),
        (b"Save profile? [y/N]: ", b"y"),
    ], 0)
    assert b"Reasoning: Off" in output
    master = [(b"Choose master [1-1]: ", b"1")]
    model = [(b"Choose model profile", b"1"), (b"Choose mode [1-3]: ", b"1")]
    output = wizard(["projects", "setup"], master + model + [
        (b"Project name: ", b"fixture-project"),
        (b"Absolute repository path on the master: ", b"/remote/repo"),
        (b"Default branch (Enter to detect): ", b""),
        (b"Register project? [y/N]: ", b"y"),
        (b"Session title (Enter for automatic): ", b"first session"),
        (b"Create session? [y/N]: ", b"n"),
    ], 0)
    assert b"Registration is saved" in output and b"Session was not created" in output
    output = wizard(["sessions", "setup"], master + [
        (b"Choose project", b"1"),
    ] + model + [
        (b"Session title (Enter for automatic): ", b"conversation"),
        (b"Create session? [y/N]: ", b"y"),
    ], 0)
    assert b"Session created:" in output and b"Open it with: tau" in output
    wizard(["sessions", "setup"], master + [(b"Choose project", b"0")], 2)
    wizard(["invites", "setup"], master + [
        (b"Invite label (e.g. laptop): ", b"new-device"),
        (b"Invite lifetime in seconds", b"901"),
    ], 2)
    wizard(["invites", "setup"], master + [
        (b"Invite label (e.g. laptop): ", b"new-device"),
        (b"Invite lifetime in seconds", b"60"),
        (b"Create connection URL? [y/N]: ", b"y"),
    ], 0)
    keep = master + [
        (b"Choose session [1-1]: ", b"1"),
        (b"Choose model setting [1-2]: ", b"1"),
        (b"Choose mode setting [1-2]: ", b"1"),
    ]
    output = wizard(["policy", "setup"], keep + [(b"Approval timeout:", b"")], 0)
    assert b"nothing was queued" in output
    output = wizard(["policy", "setup"], keep + [
        (b"Approval timeout:", b"30"),
        (b"Queue settings change? [y/N]: ", b"y"),
    ], 0)
    assert b"queued" in output
    wizard(["policy", "setup"], keep + [(b"Approval timeout:", b"29")], 2)
    wizard(["invites", "setup"], master + [(b"Invite label", b"\x1b")], 130)
else:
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
        (b"Choose reasoning", b"2"),
        (b"Authentication: 1. API key  2. No key [1/2]: ", b"1"),
        (b"API key (hidden): ", secret),
        (b"Save profile? [y/N]: ", b"n"),
    ], 0)
    assert not os.path.exists(config), "declining a profile started persistence"
