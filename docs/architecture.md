# Architecture

Tau is organized as a Rust workspace with explicit dependency direction:
foundational types and errors sit below domain logic; adapters implement
domain ports; application services coordinate use cases; binaries compose
those pieces. The master is the long-lived owner of sessions and coding
workspaces. The CLI is a client over the protocol and does not access master
storage directly.

## Main layers

- `crates/foundation/base` contains shared identifiers, time, errors, and runtime support.
- `crates/domain` owns session, event-log, replica, and queue rules.
- `crates/application` coordinates client and master workflows through ports.
- `crates/storage` provides SQLite adapters for durable state.
- `crates/protocol` owns wire DTOs and message validation.
- `crates/transport` carries frames over WebSockets without protocol or
  persistence policy.
- `crates/security` implements device pairing and the secure channel.
- `crates/agent` and `crates/agent/agent-openai` build model requests and
  connect to model providers.
- `crates/workspace/worktree-git` manages Git worktrees used for coding tasks.
- `crates/binaries/master` and `crates/binaries/cli` compose the server and
  client; `crates/binaries/relay` is a separate executable.

Protocol DTOs, domain values, and SQLite rows are distinct types with explicit
conversions. Transport remains raw I/O. Sync logic is runtime- and
transport-neutral.

## Durable state

The master uses one SQLite database for multiple sessions. Session events,
session metadata, and queue items are keyed by session identity in that shared
database. Workspace associations are separate validated file journals under
the configured worktree root. This is the implemented layout; it
differs from the earlier one-database-per-session plan. The client has its own
replica database for locally synchronized state and its own private credential
store.

The event log records durable session history. Mutable command-queue state is
stored separately and has revisioned edits, bounded admission, and a bounded
change feed. A single master-wide worker claims queue items in FIFO order. The
queue currently has global FIFO serialization; it does not provide per-session
fairness or independent concurrent execution across sessions.

Before a model request, the master builds bounded context from at most the
most recent 128 candidate session events. It limits aggregate request context to
256 KiB, history to 24 turns with each source turn shortened to 4 KiB, tool
definitions and activity to 64 KiB, and workspace status context to 8 KiB.
The current message is limited to 64 KiB and kept intact; history selection uses the latest contiguous
completed user/assistant pairs that fit. These are UTF-8 text byte limits, not
token counts or provider JSON-envelope limits. Older turns may be prefix
shortened before selection, and the master records selected, shortened, and
omitted context counts in debug diagnostics.

## Coding sessions

Model tool calls can request approval before execution. The CLI can list
pending approvals and approve or deny a specific request. The master executes
approved tools against retained per-session coding workspaces managed as Git
worktrees. Workspaces preserve uncommitted files across master restarts so a
human can inspect or continue the work later.

Review, commit, apply, output retrieval, and cleanup are explicit operations.
Apply fast-forwards the configured destination only when it is clean and has
not diverged from the workspace base. Cleanup is conservative: it removes an
unchanged workspace, while changed files and unapplied commits are retained.
See [Coding sessions](coding-sessions.md) for the operator workflow and trust
boundary.

## Wire and trust boundary

Clients pair using a single-use secret and pin the master's public key out of
band. Pairing establishes a durable device credential; subsequent sessions
use the secure channel. Paired clients share the trust domain and may access
the sessions and workspace actions authorized by the master. There is no
per-user workspace ACL.

The current wire version is 9. Clients and masters must upgrade together;
older wire versions are rejected rather than interpreted as the new workflow.

Execution requests are argv-based. Tau does not invoke a shell parser for
these requests, but the child process runs with the host's OS permissions.
Git worktrees isolate working files from the configured destination while a
task runs; they do not sandbox processes or protect the host from trusted
commands. Treat model-generated commands and connected clients as privileged
within the configured workspace's trust domain.

Mobile clients, relay-based deployments, and Postcard protocol support are
outside the implemented feature set.
