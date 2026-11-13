# Tau

Tau is a coding-agent system: a master process runs sessions, and clients (inline TUI, GUI) connect to it over an encrypted protocol.

Status: v10 rewrite in progress. See `docs/architecture.md` and `AGENTS.md`.

## Build and verify

Toolchain and checks come from the Nix flake.

```text
nix develop --command cargo build --workspace
nix develop --command ./scripts/verify.sh
```

## Run

`cargo build --workspace` builds `tau-master` and `tau`. One master and the CLI on one machine:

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
