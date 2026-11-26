# Tau

Tau is a coding-agent system. A master process on your machine runs agent sessions against your git repositories, each in its own worktree and branch. Clients connect to one or more masters over an end-to-end encrypted protocol: `tau`, a command-line client with an inline terminal UI, and `tau-gui`, a desktop app. Any paired client can follow a session, queue work, answer approvals and stop turns, and sees cached sessions while a master is offline.

- [docs/architecture.md](docs/architecture.md): crates, the session actor, storage, protocol, clients and security.
- [docs/cli.md](docs/cli.md): the `tau` CLI and inline TUI.
- [docs/gui.md](docs/gui.md): the desktop client.
- `AGENTS.md`: development conventions.

## Build and verify

The toolchain and every check come from the Nix flake. Run Cargo and repository scripts inside it.

```text
nix develop --command cargo build --workspace     # builds tau-master, tau and tau-gui
nix develop --command ./scripts/verify.sh         # the read-only gate: fmt, clippy, tests, conventions, crate graph, sqlx metadata
```

`verify.sh` builds into `.local/cargo-target`. SQLx queries are checked offline against each storage crate's `.sqlx/` metadata (`SQLX_OFFLINE=1`, exported by the shell). Repository hooks run through `hk`; never bypass them.

## Run a master

```text
export TAU_DATA_DIR=~/.local/share/tau/master   # also the default
tau-master                                      # serve; Ctrl-C or SIGTERM drains and stops
```

The data directory is created private to your user and locked, so only one master runs on it. Settings come from flags, then `TAU_*` variables, then an optional `master.toml` in the data directory:

| flag         | variable          | `master.toml` | meaning                                                                  |
| ------------ | ----------------- | ------------- | ------------------------------------------------------------------------ |
| `--data-dir` | `TAU_DATA_DIR`    |               | the data directory                                                       |
| `--listen`   | `TAU_LISTEN`      | `listen`      | the `host:port` the WebSocket listener binds; loopback by default        |
| `--endpoint` | `TAU_ENDPOINTS`   | `endpoints`   | `ws://` or `wss://` URLs put into invites; by default the listen address |
| `--name`     | `TAU_MASTER_NAME` | `name`        | display name, written at first start                                     |

`master.toml` may also tune bounds and deadlines in optional `[runtime]` and `[endpoint]` tables; unset keys keep the compiled defaults, and a zero, out-of-range, inconsistent or unknown key stops startup with an error naming it. [docs/architecture.md](docs/architecture.md#master-configuration) lists the keys.

To reach a master from another machine, bind a reachable address and advertise it, for example `--listen 0.0.0.0:<port> --endpoint ws://<host>:<port>`. Every connection is authenticated and encrypted with Noise whatever the transport.

Logs go to stderr; `-v` raises verbosity, `TAU_LOG` takes a `tracing` filter (for example `debug` or `tau_master=debug`), and `TAU_LOG_FILE` also appends them to a file.

## Pair a client

On first launch, `tau` in an interactive terminal and `tau-gui` offer to start a
local master in the background or connect to an existing one. Run `tau setup`
to open the terminal wizard again. Local setup needs `tau-master` installed
beside the client or on `PATH`. It uses `TAU_DATA_DIR` when set, otherwise a
`master/` directory inside the client config directory; `tau setup --data-dir`
selects another location. The background master continues running after the
client closes.

`tau-master invite` prints a single-use `tau://pair?…` link, asking the running master over its local `admin.sock` (or creating it directly when no master is running). Pipe it into the CLI:

```text
tau-master invite | tau masters add
```

The CLI and the GUI share one config directory (`TAU_CONFIG_DIR`, default `~/.config/tau` on Linux): `client.db` holds the registered masters, the outbox of unconfirmed changes and the offline cache, and `keys/` holds this device's key for each master. A master paired from the CLI shows up in the GUI as well.

For development resets, stop the processes using the database and run:

```text
tau-master --reset-db                            # delete master.db and exit
tau --reset-db                                   # delete the shared client.db and exit
tau-gui --reset-db                               # same client reset, without opening a window
```

These flags permanently delete the selected database and its SQLite sidecars without a confirmation prompt. They respect `--data-dir` / `TAU_DATA_DIR` for the master and `--config-dir` / `TAU_CONFIG_DIR` for the clients, and refuse while another Tau process holds the database lock. Missing databases are harmless. Keys and configuration remain. Resetting the client loses saved master connections, pending commands and cached sessions; pair again afterward. Resetting the master loses registered devices, projects, profiles and the session index. Existing session files remain, but the next startup may move them to quarantine because their projects are no longer registered.

To pair another device, create an invite from an already paired one with `tau invites create` and redeem it there with `tau masters add` (or **Add master…** in the GUI). `tau devices ls` and `tau devices revoke` manage paired devices. A paired client cannot revoke the master's last device; to recover from a lost one, run `tau-master devices list` and `tau-master devices revoke <id>` on the master's host. Revoking goes through the running master's `admin.sock` and closes the device's connections, or straight to `master.db` when no master is running.

## First session

`tau profiles setup` guides you through adding a model profile, including the
provider, model, endpoint and API key. The desktop client's **Model profiles**
screen offers the same guided setup.

For a guided start, run `tau projects setup` to register a repository and create
its first session, or `tau sessions setup` for an existing project. Use
`tau policy setup` to change session defaults and `tau invites setup` to connect
another device. These flows are also available from the desktop client.

Scripts can keep using the existing commands:

```text
tau projects add <name> <absolute repo path>
tau profiles add <name> --provider openrouter --model <model>   # API key on stdin
tau sessions new --mode agent --profile <profile id>
tau                                                    # inline TUI on the latest session
```

A profile's provider is `openrouter` (with optional fallback models and upstream routing) or `openai` for any OpenAI-compatible chat-completions endpoint given by `--base-url`; `--reasoning` and `--reasoning-budget` set the reasoning effort or budget, and `tau profiles update` edits a profile later. `tau models ls --query <text>` searches OpenRouter's model catalogue, which the master caches. Finished turns report token usage and, where the provider bills it, cost.

Modes: `ask` and `plan` give the model read-only tools; `agent` also lets it edit files and run commands, each gated by session allow-rules or your approval. The session works in its own worktree under the master's data directory on branch `tau/<project-slug>/<session-id>`; `tau commit` and `tau apply` bring the work back into the repository.

A few everyday commands:

```text
tau sessions ls                                # every master, grouped by master and project
tau send --session <id> "fix the failing test" # queue a turn; --wait waits for its outcome
tau approvals                                  # pending approvals of every session
tau approve <session> <approval>
tau follow --session <id>                      # print the transcript as it commits
```

See [docs/cli.md](docs/cli.md) for the full command set, rule syntax, exit codes and keys.

## Desktop client

```text
tau-gui                 # every master paired in the config directory
tau-gui --demo          # built-in sample sessions, sends nothing
```

On Linux, run it from the Nix dev shell, which puts the windowing and graphics libraries on the library path: `nix develop --command cargo run -p tau-gui`. See [docs/gui.md](docs/gui.md).

## Development session

`scripts/tau-dev-zellij.sh` starts a Zellij session with a master pane and a client pane, each rebuilt by `watchexec` when sources change. State lives in `.tau/` (`TAU_DATA_DIR=.tau/master`, `TAU_CONFIG_DIR=.tau/client`). On first run the client pane pairs through `tau-master invite | tau masters add` and creates a project for this repository, a profile and an `agent` session.

The profile points at an OpenAI-compatible server set by `TAU_OPENAI_BASE_URL`, `TAU_OPENAI_MODEL` and `TAU_OPENAI_API_KEY`. Logs go to `.tau/master/logs/`; read them there rather than from the panes, since the inline TUI draws into its terminal. `--dry-run` prints the layout without starting Zellij.
