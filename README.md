# hn-code

hn-code is a coding-agent system. A master process on your machine runs agent sessions against your git repositories, working directly in their folders. Clients connect to one or more masters over an end-to-end encrypted protocol: `hn-code`, a command-line client with an inline terminal UI, and `hn-code-gui`, a desktop app. Any paired client can follow a session, queue work, answer approvals and stop turns, and sees cached sessions while a master is offline.

- [docs/architecture.md](docs/architecture.md): crates, the session actor, storage, protocol, clients and security.
- [docs/cli.md](docs/cli.md): the `hn-code` CLI and inline TUI.
- [docs/gui.md](docs/gui.md): the desktop client.
- [docs/evaluation.md](docs/evaluation.md): comparing builds on real models.
- `AGENTS.md`: development conventions.

## Get started

### Build

The toolchain comes from the Nix flake. Build, then put the binaries on your `PATH`:

```text
nix develop --command cargo build --workspace     # hn-code-master, hn-code-script-host, hn-code, hn-code-gui
export PATH="$PWD/.local/cargo-target/debug:$PATH"
```

The dev shell sets `CARGO_TARGET_DIR` to `.local/cargo-target`, so the binaries land in its `debug/` directory. `hn-code` starts the master from `hn-code-master` beside it or on `PATH`, and the master starts `hn-code-script-host` beside itself, so keep them together. To install instead, run `nix develop --command cargo install --locked --root ~/.local --path crates/binaries/<master|script-host|cli|gui>` for each and add `~/.local/bin` to `PATH`.

### Install with Nix

```text
nix profile install .                # every program; or .#hn-code-master, .#hn-code-cli, .#hn-code-gui
nix run .#hn-code-gui
```

`hn-code-master` contains the master and its script helper, which must stay in one directory. The CLI and GUI packages find the master of the same build, and the GUI needs no dev shell. On a system other than NixOS the GUI may not be able to load the host's graphics drivers; set `ICED_BACKEND=tiny-skia` to draw in software.

### Set up and chat

Run `hn-code`. On a computer with nothing set up it opens the setup wizard (`hn-code setup` opens it again at any time):

1. start a hn-code server (the master) on this computer, in the background;
2. name this device;
3. add a model: provider, model and API key;
4. add a project: a Git repository on this computer;
5. start a session.

At the end it opens the chat. Quit and run `hn-code` again to continue where you left off. The server keeps running after `hn-code` exits; manage it with:

```text
hn-code master status     # running or stopped, address, log file
hn-code master start      # start it again (reports it when already running)
hn-code master stop       # drain and stop it
```

`hn-code-gui` does the same on one screen, **Setup**: it starts the master on this computer, finds a model server there or takes an OpenRouter or OpenAI-compatible key, asks for a project folder, and **Start coding** creates the session. Run it from the Nix shell on Linux: `nix develop --command hn-code-gui`.

### Use a master on another computer

On the master's computer, `hn-code-master invite` prints a single-use `hn-code://pair?…` link (or `hn-code invites create` from an already paired device). On this computer, run `hn-code setup` and choose to connect to an existing server, or pipe the link in:

```text
hn-code-master invite | hn-code masters add
```

Pairing the same master again updates its stored address. The master must listen on a reachable address: see [Run a master by hand](#run-a-master-by-hand).

The CLI and the GUI share one config directory (`HN_CODE_CONFIG_DIR`, default `~/.config/hn-code` on Linux): `client.db` holds the registered masters, the outbox of unconfirmed changes and the offline cache, and `keys/` holds this device's key for each master. A master paired from the CLI shows up in the GUI as well.

To pair another device, create a link from an already paired one with `hn-code invites setup` (or **Connect another device** in the GUI) and redeem it there. `hn-code devices ls` and `hn-code devices revoke` manage paired devices. A paired client cannot revoke the master's last device; to recover from a lost one, run `hn-code-master devices list` and `hn-code-master devices revoke <id>` on the master's host.

### Reset

For development resets, stop the processes using the database first.

```text
hn-code-master --reset-db                            # delete master.db and exit
hn-code --reset-db                                   # delete the shared client.db and exit
hn-code-gui --reset-db                               # same client reset, without opening a window
```

These flags permanently delete the selected database and its SQLite sidecars without a confirmation prompt. They respect `--data-dir` / `HN_CODE_DATA_DIR` for the master and `--config-dir` / `HN_CODE_CONFIG_DIR` for the clients, and refuse while another hn-code process holds the database lock. Missing databases are harmless. Keys and configuration remain. Resetting the client loses saved master connections, pending commands and cached sessions; pair again afterward. Resetting the master loses registered devices, projects, profiles and the session index. Existing session files remain, but the next startup may move them to quarantine because their projects are no longer registered.

### Now chat

With a model, a project and a session in place, `hn-code` opens the chat on the latest session, and `hn-code-gui` shows it in the sidebar. See [docs/cli.md](docs/cli.md) and [docs/gui.md](docs/gui.md).

## Everyday use

Modes: `ask` and `plan` give the model read-only tools; `agent` also lets it edit files and run commands. What may run without asking is a saved default of the master, shared by every device and applied to new sessions: a new master starts with editing and commands allowed, and commands are not sandboxed. Change it with `hn-code defaults set --edit ask --commands ask`, or in the GUI under **Session defaults**; anything not allowed waits for session allow-rules or your approval. The session works directly in the project folder and records which files each turn changed; committing is up to you. Finished turns report token usage and, where the provider bills it, cost.

```text
hn-code sessions ls                                # every master, grouped by master and project
hn-code send --session <id> "fix the failing test" # queue a turn; --wait waits for its outcome
hn-code approvals                                  # pending approvals of every session
hn-code approve <session> <approval>
hn-code defaults show                              # what new sessions start with
hn-code servers ls                                 # model servers: requests at once and the queue
hn-code follow --session <id>                      # print the transcript as it commits
```

More wizards: `hn-code profiles setup` (add a model), `hn-code projects setup`, `hn-code sessions setup`, `hn-code policy setup`, `hn-code invites setup`. For scripts, `hn-code setup --non-interactive` and the plain commands cover the same ground; see [docs/cli.md](docs/cli.md) for the full command set, rule syntax, exit codes and keys.

## Run a master by hand

`hn-code master start` is the normal way to run a master. `hn-code-script-host` must sit beside `hn-code-master`, from the same build: it runs the model's scripts. To run one in the foreground, or to expose it to other machines:

```text
export HN_CODE_DATA_DIR=~/.local/share/hn-code/master   # also the default
hn-code-master                                      # serve; Ctrl-C or SIGTERM drains and stops
```

The data directory is created private to your user and locked, so only one master runs on it. Settings come from flags, then `HN_CODE_*` variables, then an optional `master.toml` in the data directory:

| flag         | variable              | `master.toml` | meaning                                                                  |
| ------------ | --------------------- | ------------- | ------------------------------------------------------------------------ |
| `--data-dir` | `HN_CODE_DATA_DIR`    |               | the data directory                                                       |
| `--listen`   | `HN_CODE_LISTEN`      | `listen`      | the `host:port` the WebSocket listener binds; loopback by default        |
| `--endpoint` | `HN_CODE_ENDPOINTS`   | `endpoints`   | `ws://` or `wss://` URLs put into invites; by default the listen address |
| `--name`     | `HN_CODE_MASTER_NAME` | `name`        | display name, written at first start                                     |

The first background start (`hn-code master start`) picks a free loopback port and stores it as `listen` in `master.toml`; later starts reuse it. A foreground `hn-code-master` without a configured listener uses its compiled default address.

`master.toml` may also tune bounds and deadlines in optional `[runtime]` and `[endpoint]` tables; unset keys keep the compiled defaults, and a zero, out-of-range, inconsistent or unknown key stops startup with an error naming it. [docs/architecture.md](docs/architecture.md#master-configuration) lists the keys.

To reach a master from another machine, bind a reachable address and advertise it, for example `--listen 0.0.0.0:<port> --endpoint ws://<host>:<port>`. Every connection is authenticated and encrypted with Noise whatever the transport.

Logs go to stderr, and a background master also writes `logs/master.log` in its data directory. `-v` raises verbosity, `HN_CODE_LOG` takes a `tracing` filter (for example `debug` or `hn_code_master=debug`), and `HN_CODE_LOG_FILE` also appends them to a file.

### As a user service

On Linux, the flake's Home Manager module runs the master as a systemd user service, as you:

```nix
{
  imports = [ hn-code.homeModules.default ];

  services.hn-code-master = {
    enable = true;
    listen = "127.0.0.1:4321";
    settings.runtime.actor_shutdown_deadline_s = 30;           # the tables of master.toml
    environmentFiles = [ "/run/user/1000/secrets/hn-code.env" ]; # read at start, never stored
  };
}
```

It uses the default data directory, so `hn-code setup` and `hn-code master status` find it. Stop a master started with `hn-code master start` first: only one may hold the directory. With `settings`, the module links `master.toml` and refuses to replace a file already there.

Stopping the service drains the master before anything else in its control group is killed, and the stop timeout follows the configured shutdown deadlines. Commands run with the service's `searchPath`, not your shell's `PATH`; add the directories your projects need, or capture a project's dev shell as its [command environment](docs/cli.md#command-environment), which needs `nix` on that path. Everything in `settings` ends up in the world-readable Nix store. Values that must not go there belong in `environmentFiles`, and provider keys go to the master through a client as usual. A user service runs while you are logged in; `loginctl enable-linger` keeps it running after that.

## Verify

```text
nix develop --command ./scripts/verify.sh         # the read-only gate: fmt, clippy, tests, conventions, crate graph, sqlx metadata
```

The tests that capture with a real Nix are not part of it, because they write to the Nix store. This runs them against a private store, offline, on Linux with unprivileged user namespaces:

```text
nix develop --command scripts/test_real_nix.sh
```

The gate runs its independent checks concurrently, each in its own Cargo target subdirectory, and prints only a failed check's output. Test runs stay serialized because several tests are timing-sensitive.

SQLx queries are checked offline against each storage crate's `.sqlx/` metadata (`SQLX_OFFLINE=1`, exported by the shell). Repository hooks run through `hk`; never bypass them.

## Desktop client

```text
hn-code-gui                 # every master paired in the config directory
hn-code-gui --demo          # built-in sample sessions, sends nothing
hn-code-gui --gallery       # every UI component in every state
```

On Linux, run it from the Nix dev shell, which puts the windowing and graphics libraries on the library path: `nix develop --command cargo run -p hn-code-gui`. See [docs/gui.md](docs/gui.md).

## Development session

`scripts/hn-code-dev-zellij.sh` starts a Zellij session with a master pane and a client pane, each rebuilt by `watchexec` when sources change; the master pane builds the script helper too. State lives in `.hn-code/` (`HN_CODE_DATA_DIR=.hn-code/master`, `HN_CODE_CONFIG_DIR=.hn-code/client`). On first run the client pane runs `hn-code setup --non-interactive`: it pairs with the master pane's server and creates a model profile, a project for this repository and an `agent` session.

The profile points at an OpenAI-compatible server set by `HN_CODE_OPENAI_BASE_URL`, `HN_CODE_OPENAI_MODEL` and `HN_CODE_OPENAI_API_KEY`. Logs go to `.hn-code/master/logs/`; read them there rather than from the panes, since the inline TUI draws into its terminal. `--dry-run` prints the layout without starting Zellij.
