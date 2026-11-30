# Tau

Tau is a coding-agent system. A master process on your machine runs agent sessions against your git repositories, each in its own worktree and branch. Clients connect to one or more masters over an end-to-end encrypted protocol: `tau`, a command-line client with an inline terminal UI, and `tau-gui`, a desktop app. Any paired client can follow a session, queue work, answer approvals and stop turns, and sees cached sessions while a master is offline.

- [docs/architecture.md](docs/architecture.md): crates, the session actor, storage, protocol, clients and security.
- [docs/cli.md](docs/cli.md): the `tau` CLI and inline TUI.
- [docs/gui.md](docs/gui.md): the desktop client.
- `AGENTS.md`: development conventions.

## Get started

### Build

The toolchain comes from the Nix flake. Build, then put the binaries on your `PATH`:

```text
nix develop --command cargo build --workspace     # tau-master, tau, tau-gui
export PATH="$PWD/.local/cargo-target/debug:$PATH"
```

The dev shell sets `CARGO_TARGET_DIR` to `.local/cargo-target`, so the binaries land in its `debug/` directory. `tau` starts the master from `tau-master` beside it or on `PATH`, so keep them together. To install instead, run `nix develop --command cargo install --locked --root ~/.local --path crates/binaries/<master|cli|gui>` for each and add `~/.local/bin` to `PATH`.

### Set up and chat

Run `tau`. On a computer with nothing set up it opens the setup wizard (`tau setup` opens it again at any time):

1. start a Tau server (the master) on this computer, in the background;
2. name this device;
3. add a model: provider, model and API key;
4. add a project: a Git repository on this computer;
5. start a session.

At the end it opens the chat. Quit and run `tau` again to continue where you left off. The server keeps running after `tau` exits; manage it with:

```text
tau master status     # running or stopped, address, log file
tau master start      # start it again (reports it when already running)
tau master stop       # drain and stop it
```

`tau-gui` offers the same first-run flow in a window: **Start master and connect**, device name, model, project, session, then **Open chat**. Run it from the Nix shell on Linux: `nix develop --command tau-gui`.

### Use a master on another computer

On the master's computer, `tau-master invite` prints a single-use `tau://pair?…` link (or `tau invites create` from an already paired device). On this computer, run `tau setup` and choose to connect to an existing server, or pipe the link in:

```text
tau-master invite | tau masters add
```

Pairing the same master again updates its stored address. The master must listen on a reachable address: see [Run a master by hand](#run-a-master-by-hand).

The CLI and the GUI share one config directory (`TAU_CONFIG_DIR`, default `~/.config/tau` on Linux): `client.db` holds the registered masters, the outbox of unconfirmed changes and the offline cache, and `keys/` holds this device's key for each master. A master paired from the CLI shows up in the GUI as well.

To pair another device, create a link from an already paired one with `tau invites setup` (or **Connect another device** in the GUI) and redeem it there. `tau devices ls` and `tau devices revoke` manage paired devices. A paired client cannot revoke the master's last device; to recover from a lost one, run `tau-master devices list` and `tau-master devices revoke <id>` on the master's host.

### Reset

For development resets, stop the processes using the database first.

```text
tau-master --reset-db                            # delete master.db and exit
tau --reset-db                                   # delete the shared client.db and exit
tau-gui --reset-db                               # same client reset, without opening a window
```

These flags permanently delete the selected database and its SQLite sidecars without a confirmation prompt. They respect `--data-dir` / `TAU_DATA_DIR` for the master and `--config-dir` / `TAU_CONFIG_DIR` for the clients, and refuse while another Tau process holds the database lock. Missing databases are harmless. Keys and configuration remain. Resetting the client loses saved master connections, pending commands and cached sessions; pair again afterward. Resetting the master loses registered devices, projects, profiles and the session index. Existing session files remain, but the next startup may move them to quarantine because their projects are no longer registered.

### Now chat

With a model, a project and a session in place, `tau` opens the chat on the latest session, and `tau-gui` shows it in the sidebar. See [docs/cli.md](docs/cli.md) and [docs/gui.md](docs/gui.md).

## Everyday use

Modes: `ask` and `plan` give the model read-only tools; `agent` also lets it edit files and run commands, each gated by session allow-rules or your approval. The session works in its own worktree under the master's data directory on branch `tau/<project-slug>/<session-id>`; `tau commit` and `tau apply` bring the work back into the repository. Finished turns report token usage and, where the provider bills it, cost.

```text
tau sessions ls                                # every master, grouped by master and project
tau send --session <id> "fix the failing test" # queue a turn; --wait waits for its outcome
tau approvals                                  # pending approvals of every session
tau approve <session> <approval>
tau follow --session <id>                      # print the transcript as it commits
```

More wizards: `tau profiles setup` (add a model), `tau projects setup`, `tau sessions setup`, `tau policy setup`, `tau invites setup`. For scripts, `tau setup --non-interactive` and the plain commands cover the same ground; see [docs/cli.md](docs/cli.md) for the full command set, rule syntax, exit codes and keys.

## Run a master by hand

`tau master start` is the normal way to run a master. To run one in the foreground, or to expose it to other machines:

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

The first background start (`tau master start`) picks a free loopback port and stores it as `listen` in `master.toml`; later starts reuse it. A foreground `tau-master` without a configured listener uses its compiled default address.

`master.toml` may also tune bounds and deadlines in optional `[runtime]` and `[endpoint]` tables; unset keys keep the compiled defaults, and a zero, out-of-range, inconsistent or unknown key stops startup with an error naming it. [docs/architecture.md](docs/architecture.md#master-configuration) lists the keys.

To reach a master from another machine, bind a reachable address and advertise it, for example `--listen 0.0.0.0:<port> --endpoint ws://<host>:<port>`. Every connection is authenticated and encrypted with Noise whatever the transport.

Logs go to stderr, and a background master also writes `logs/master.log` in its data directory. `-v` raises verbosity, `TAU_LOG` takes a `tracing` filter (for example `debug` or `tau_master=debug`), and `TAU_LOG_FILE` also appends them to a file.

## Verify

```text
nix develop --command ./scripts/verify.sh         # the read-only gate: fmt, clippy, tests, conventions, crate graph, sqlx metadata
```

SQLx queries are checked offline against each storage crate's `.sqlx/` metadata (`SQLX_OFFLINE=1`, exported by the shell). Repository hooks run through `hk`; never bypass them.

## Desktop client

```text
tau-gui                 # every master paired in the config directory
tau-gui --demo          # built-in sample sessions, sends nothing
```

On Linux, run it from the Nix dev shell, which puts the windowing and graphics libraries on the library path: `nix develop --command cargo run -p tau-gui`. See [docs/gui.md](docs/gui.md).

## Development session

`scripts/tau-dev-zellij.sh` starts a Zellij session with a master pane and a client pane, each rebuilt by `watchexec` when sources change. State lives in `.tau/` (`TAU_DATA_DIR=.tau/master`, `TAU_CONFIG_DIR=.tau/client`). On first run the client pane runs `tau setup --non-interactive`: it pairs with the master pane's server and creates a model profile, a project for this repository and an `agent` session.

The profile points at an OpenAI-compatible server set by `TAU_OPENAI_BASE_URL`, `TAU_OPENAI_MODEL` and `TAU_OPENAI_API_KEY`. Logs go to `.tau/master/logs/`; read them there rather than from the panes, since the inline TUI draws into its terminal. `--dry-run` prints the layout without starting Zellij.
