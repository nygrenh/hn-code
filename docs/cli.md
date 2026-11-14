# Using Tau

How to drive sessions from the `tau` CLI, the inline TUI and `tau-gui`. `tau --help` and `tau <command> --help` list every flag and its limits.

## Modes and tools

A session has a mode; `tau send --mode` overrides it for one turn.

| mode    | tools offered to the model                         |
| ------- | -------------------------------------------------- |
| `ask`   | read-only tools: `read_file`, `search`             |
| `plan`  | read-only tools: `read_file`, `search`             |
| `agent` | all built-in tools, gated by allow-rules/approvals |

Built-in workspace tools (`tau-tools-workspace`):

- `read_file`: read a UTF-8 text file in the worktree (`read_workspace`).
- `search`: search the worktree's text files line by line (`read_workspace`).
- `edit`: replace text that occurs exactly once in a file (`write_workspace`).
- `write`: create a file or replace its whole contents (`write_workspace`).
- `run_command`: run a shell command with `/bin/sh -c` in the worktree root; per-call `timeout` in seconds (`run_process`, `write_workspace`).

Reads are always allowed. In `agent` mode every other effect needs a matching session allow-rule or an approval. `network` and `external` effects only accept a rule that names the tool, never a `*` rule.

## Worktrees

Each session works in its own git worktree at `<data>/sessions/<session-id>/worktree`, where `<data>` is the master's `TAU_DATA_DIR`. Its branch is `tau/<project-slug>/<session-id>`. The project's repository is left alone until `tau apply`.

## Approvals

When a tool call needs approval, the turn waits until someone answers. The first answer wins, from any client.

```text
tau approvals [--session <id> [--recent]] [--limit <n>]
tau approve <session> <approval> [--remember TOOL:EFFECT[:MATCHER]]
tau deny <session> <approval> [--reason <text>]
```

`tau approvals` lists pending approvals of every session, or of one session with `--session`; `--recent` adds recently resolved ones. `--remember` approves and adds a session allow-rule:

- `TOOL`: a tool name or `*`.
- `EFFECT`: `read_workspace`, `write_workspace`, `run_process`, `network` or `external`.
- `MATCHER`: `*` (any arguments, the default), `argv=WORD…` (commands whose argv starts with these space-separated words) or `glob=PATTERN` (paths matching a glob).

For example `tau approve <session> <approval> --remember 'run_command:run_process:argv=cargo test'`. The deny reason is shown to the model.

`approve` and `deny` exit with code 11 (`approval_resolved`) when the approval was already answered; the message says how and by whom.

## Workspace actions

These run on the session's workspace lane, queued behind other work. They are not mode-gated.

```text
tau exec <session> [--cwd <dir>] [--timeout-s <seconds>] [--wait] -- <argv>...
tau commit <session> -m <message> [--wait]
tau apply <session> [--target <branch>] [--wait]
```

- `exec` runs `argv` directly (no shell) in the worktree; `--cwd` is relative to the worktree root and must stay inside it. `--timeout-s` kills the command after that many seconds.
- `commit` commits the worktree on the session branch.
- `apply` merges the session branch into `--target`, or into the project's default branch.
- `--wait` waits for the action, prints its output, and sets the exit code from its outcome.

## Exit codes

| code | meaning                                                        |
| ---- | -------------------------------------------------------------- |
| 0    | success; with `--wait`, the turn or workspace action succeeded |
| 1    | internal failure (runtime, terminal, protocol)                 |
| 2    | usage error: bad arguments or no master/session to act on      |
| 3    | local configuration or store failure                           |
| 4    | the master could not be reached, or refuses this device        |
| 5    | the master rejected the request                                |
| 6    | pairing failed                                                 |
| 7    | the deadline passed; a change may or may not have been applied |
| 8    | `--wait`: the turn or workspace action failed                  |
| 9    | `--wait`: the turn or workspace action was stopped             |
| 10   | `--wait`: the turn or workspace action was interrupted         |
| 11   | `approve`/`deny`: the approval was already resolved            |
| 130  | interrupted by Ctrl-C                                          |

## Inline TUI

`tau` with no command opens the inline TUI on the latest session (or `--session <id>`). While an approval waits, a prompt takes the composer's place:

- `a` or `y`: approve.
- `r`: approve and remember the suggested allow-rule shown in the hint (only when one is offered).
- `d` or `n`: deny; type a reason for the model, then Enter to deny or Esc to go back.
- Esc outside the reason editor stops the running turn.

The terminal bell rings when a session awaits approval and when a turn finishes or fails. `--no-bell` or `TAU_NO_BELL` turns it off.

## GUI

`tau-gui` is the desktop client. It is a shell for now: it is not yet connected to a master. `tau-gui --demo` shows built-in sample sessions; `--config-dir` sets where UI state is kept. On Linux the Nix dev shell puts the windowing and graphics libraries on `LD_LIBRARY_PATH`, so `cargo run -p tau-gui -- --demo` opens a window from it.
