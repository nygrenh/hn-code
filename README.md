# Tau

Tau is a coding-agent system: a master process runs sessions, and clients (inline TUI, GUI) connect to it over an encrypted protocol.

Status: v10 rewrite in progress. See `docs/architecture.md`, `docs/cli.md` and `AGENTS.md`.

## Build and verify

Toolchain and checks come from the Nix flake.

```text
nix develop --command cargo build --workspace
nix develop --command ./scripts/verify.sh
```

## Run

`cargo build --workspace` builds `tau-master`, `tau` and `tau-gui`. One master and the CLI on one machine:

```text
export TAU_DATA_DIR=~/.local/share/tau/master
tau-master                                   # serve; Ctrl-C or SIGTERM drains and stops
tau-master invite | tau masters add          # pair this CLI
tau projects add <name> <absolute repo path>
tau profiles add <name> --provider openai --model <model> [--base-url <url>]   # API key on stdin
tau sessions new --mode ask --profile <profile id>
tau                                          # inline TUI on the latest session
```

`tau-master` reads flags, then `TAU_*` variables (`TAU_LISTEN`, `TAU_ENDPOINTS`, `TAU_MASTER_NAME`), then an optional `master.toml` in the data directory. `scripts/tau-dev-zellij.sh` runs both with live rebuilds.

The CLI and `tau-gui` keep their state in one config directory (`TAU_CONFIG_DIR`, default `~/.config/tau`): `client.db` holds the master registry, the outbox of unconfirmed changes and an offline cache, and `keys/` holds this device's keys.

```text
tau masters ls                               # label, id, active/revoked, last ready, auto-connect
tau masters set <master> --auto-connect off  # connect only when a command needs it
tau masters rm <master> [--revoke]           # forget it; --revoke revokes this device first
tau invites create [--label <l>] [--ttl <s>] # prints a tau://pair URI for another device
tau invites ls | tau invites revoke <invite>
tau devices ls | tau devices rename <device> <name> | tau devices revoke <device>
tau sessions ls                              # several masters: grouped by master and project
```

An unreachable master's sessions are listed from the cache, marked offline (`"source": "cache"` in `--json`).

## Work in a session

Modes: `ask` and `plan` offer the model only the read-only tools (`read_file`, `search`); `agent` adds `edit`, `write` and `run_command`, each gated by session allow-rules or an approval. Each session works in its own git worktree at `<data>/sessions/<session-id>/worktree` on branch `tau/<project-slug>/<session-id>`.

```text
tau approvals                                # pending approvals of every session
tau approve <session> <approval> [--remember TOOL:EFFECT[:MATCHER]]
tau deny <session> <approval> [--reason <text>]
tau exec <session> [--cwd <dir>] [--timeout-s <s>] [--wait] -- <argv>...
tau commit <session> -m <message> [--wait]
tau apply <session> [--target <branch>] [--wait]
```

Sessions, queue and history:

```text
tau sessions rename|archive|unarchive <session> …
tau sessions delete <session> --yes
tau sessions search <words>
tau queue <session> [--follow]               # also: queue move|edit|steer|cancel
tau regenerate <session> [--wait]
tau edit-resend <session> <turn> [<text>]
tau retry <session> <item>
tau branch list|switch <session> …
tau policy show|set <session> …
tau title generate <session>
tau follow --session <id> [--stream]         # --stream: live deltas and tool output as NDJSON
```

A mutating command takes `--idempotency-key <uuid>` so a rerun is safe, and `--rebase` re-issues a queue edit that lost a revision race.

`approve` and `deny` exit with code 11 when the approval was already resolved; a lost race or refused precondition exits 12. In the inline TUI an approval prompt replaces the composer: `a`/`y` approves, `r` approves and remembers the suggested rule, `d`/`n` denies with a reason, Esc stops the turn. The bell rings for approvals and finished turns unless `--no-bell` or `TAU_NO_BELL` is set.

`tau-gui` is the desktop client; it opens the same `client.db` and shows every paired master, offline ones from the cache. `tau-gui --demo` shows sample sessions. On Linux run it from the Nix dev shell, which provides its runtime libraries.

`docs/cli.md` has the details: rule syntax, exit codes, tools and keys.
