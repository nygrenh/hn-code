# Architecture

Tau v10 rewrite in progress. This page is a summary; the full document lands with the rewrite.

- A master process owns projects, sessions, devices, invites, and model profiles.
- Each session is one supervised actor: the single writer of its own SQLite database and hash-chained event log. Work runs through lanes, resources, and a work-item queue.
- The master database holds metadata, the session index, devices, and invites. Clients share one `client.db` per device: master registry, durable outbox and offline cache.
- Clients (inline TUI, GUI) are built on `tau-client-state`, a sans-I/O core with no tokio, transport, or crypto dependency.
- Clients and master talk over Noise-secured raw transport using the `tau-protocol` DTOs; postcard is the primary codec, JSON the diagnostic one.
- `tau-event-records` owns the canonical event format shared by master and clients.
- `tau-master` only composes: it locks the data directory, opens the SQLite, blob and key-store adapters, starts `tau-master-runtime` and then `tau-master-endpoint` with the local `admin.sock`, and drains them in reverse on SIGINT/SIGTERM.
- The `tau` inline TUI (G7) is a hand-written renderer over native scrollback in `tau-tui-inline`; it does not use ratatui.
- Each session works in its own git worktree under the master data directory, on a `tau/<project-slug>/<session-id>` branch. Exec, commit and apply run on the session's workspace lane.
- Tools declare effects. Reads are always allowed; in `agent` mode other effects need a session allow-rule or a durable approval, which any client may answer (first answer wins). `ask` and `plan` offer only read-only tools.
- `tau-gui` (iced) runs the same client runtime as the CLI over the shared config directory.
- Crate graph rules are in `AGENTS.md` and enforced by `scripts/check_crate_graph.*`.

Usage: `docs/cli.md`. Planned docs: protocol, storage, queue and lanes, clients, security.
