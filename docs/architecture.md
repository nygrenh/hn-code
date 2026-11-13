# Architecture

Tau v10 rewrite in progress. This page is a summary; the full document lands with the rewrite.

- A master process owns projects, sessions, devices, invites, and model profiles.
- Each session is one supervised actor: the single writer of its own SQLite database and hash-chained event log. Work runs through lanes, resources, and a work-item queue.
- The master database holds metadata, the session index, devices, and invites. Clients keep a local cache.
- Clients (inline TUI, GUI) are built on `tau-client-state`, a sans-I/O core with no tokio, transport, or crypto dependency.
- Clients and master talk over Noise-secured raw transport using the `tau-protocol` DTOs; postcard is the primary codec, JSON the diagnostic one.
- `tau-event-records` owns the canonical event format shared by master and clients.
- `tau-master` only composes: it locks the data directory, opens the SQLite, blob and key-store adapters, starts `tau-master-runtime` and then `tau-master-endpoint` with the local `admin.sock`, and drains them in reverse on SIGINT/SIGTERM.
- The `tau` inline TUI (G7) is a hand-written renderer over native scrollback in `tau-tui-inline`; it does not use ratatui.
- Crate graph rules are in `AGENTS.md` and enforced by `scripts/check_crate_graph.*`.

Planned docs: protocol, storage, queue and lanes, clients, security.
