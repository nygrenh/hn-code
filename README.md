# Tau

Tau is a coding-agent system: a master process runs sessions, and clients (inline TUI, GUI) connect to it over an encrypted protocol.

Status: v10 rewrite in progress. See `docs/architecture.md` and `AGENTS.md`.

## Build and verify

Toolchain and checks come from the Nix flake.

```text
nix develop --command cargo build --workspace
nix develop --command ./scripts/verify.sh
```
