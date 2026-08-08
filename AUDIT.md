# Repository audit

Audit base: `master` at `894fa2e`. The local design files used for this audit
exist in the original checkout but are ignored by Git (`/.local/`), so they are
not part of the committed design history.

## Completed findings

- Event-log and SQLite restoration now preserve opaque event payloads locally;
  `sync` remains the semantic admission gate and rejects unknown wire events
  without advancing its cursor. Direct replica wire ingestion cannot bypass
  that gate.
- Master resume requests validate sequence and previous-hash cursor state, and
  clients reject responses whose cursor does not match the supplied events
  before persisting anything.
- The client transport enables `wss://` with rustls native roots and reports
  transport TLS accurately through `is_secure()`. Noise remains a separate
  application-layer channel.

## Deferred findings

- `agent`, `agent-openai`, `blobs`, `blobs-fs`, `exec`, `exec-local`,
  `worktree`, `worktree-git`, `key-store`, `mobile-core`, and `relay` remain
  scaffolds or partial adapters. Implementing them requires product-level
  policy (provider protocol, blob layout, process/worktree policy, platform
  credentials, or relay protocol), so this audit does not invent behavior.
- The CLI/master composition still uses `ClientConfig::development()` and
  `ServerConfig::development()`: Noise encrypts traffic, but long-lived peer
  authentication and key persistence are not wired. Pairing and key-store
  work are required before treating this composition as production-ready.
- The current vertical slice exposes messages, checkpoints, completion, and
  resume. The broader design’s tool calls, approvals, file changes,
  checkpoints-as-metadata, snapshots, global catalog, and blob references
  remain unimplemented rather than being represented by speculative DTOs.
