# Architecture

hn-code is a coding-agent system. One **master** process per machine owns projects, sessions, model profiles and paired devices, and runs the agent. **Clients** (the `hn-code` CLI with its inline TUI, and the `hn-code-gui` desktop app) connect to one or more masters over an end-to-end encrypted protocol, keep an offline cache, and render sessions.

Usage is in [cli.md](cli.md) and [gui.md](gui.md); conventions are in `AGENTS.md`.

## Layers and crates

Crates live at `crates/<category>/<crate>` with package names `hn-code-<crate>`. A category's `base/` directory holds its lowest-level crates.

| layer              | crates                                                                                                                                                                                                            | role                                                                                                                                           |
| ------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| foundation         | `base`, `error-base`, `id-base`, `time-base`, `integrity-base`, `money-base`, `observe-base`, `runtime-base`, `process-tree-base`                                                                                 | ids, timestamps, SHA-256 digests, money, the error macro, logging facade, task owners, blocking pool, contained process trees and their reaper |
| serialization      | `serde-base`, `json-base`, `data-shape`                                                                                                                                                                           | the pinned canonical postcard encoding, a narrow JSON surface, bounded descriptions of data of unknown form                                    |
| security           | `crypto-base`, `crypto`, `secure-channel`                                                                                                                                                                         | Noise keys and fingerprints; the transport-agnostic Noise XX channel                                                                           |
| platform           | `key-store`                                                                                                                                                                                                       | secrets on disk: master identity, device keys, provider API keys                                                                               |
| transport          | `transport-base`, `transport-server`, `transport-client`                                                                                                                                                          | bounded raw WebSocket I/O of opaque binary messages                                                                                            |
| protocol           | `protocol`, `codec-postcard`, `codec-json`, `event-records`                                                                                                                                                       | wire DTOs, the kind registry and frame header; the two body codecs; the canonical durable event format                                         |
| domain             | `event-log`, `session`, `work-queue`, `catalog`                                                                                                                                                                   | pure logic: chain verification, the session aggregate, lanes and scheduling, the master catalog                                                |
| ports and adapters | `agent` ◄ `agent-openai`, `agent-openrouter` (over `agent-http-base`), `tools-workspace`, `agent-script` (over `frame-protocol`); `exec` ◄ `exec-local`, `env-nix`; `folder` ◄ `folder-git`; `blobs` ◄ `blobs-fs` | model providers and catalogues, tools, scripts and their helper protocol, command execution, change tracking, blob storage                     |
| storage            | `storage-base`, `master-sqlite`, `session-sqlite`, `client-cache-sqlite`                                                                                                                                          | the one SQLite open path and the three schema crates                                                                                           |
| application        | `turn-engine`, `session-runtime`, `master-runtime`, `master-endpoint`                                                                                                                                             | the turn loop, the session actor, the master runtime and its protocol server                                                                   |
| client             | `client-state`, `client-present`, `client-runtime`, `tui-inline`, `tui-wizard`                                                                                                                                    | sans-I/O client core, shared wording, its async driver, the inline terminal renderer, the terminal wizards                                     |
| binaries           | `process-base`, `master`, `script-host`, `cli`, `gui`                                                                                                                                                             | `hn-code-master`, `hn-code-script-host`, `hn-code`, `hn-code-gui`                                                                              |

Dependency direction runs downward. The rules below are enforced by `scripts/check_crate_graph.py`, which `scripts/verify.sh` runs:

- Protocol crates depend on no domain, application, storage, client or binary crate.
- Domain crates use only `hn-code-event-records` from the protocol category: it is a format crate that owns the canonical event bytes.
- Protocol DTOs meet domain types only in `hn-code-master-endpoint` (server) and `hn-code-client-state` (client).
- Application crates never depend on concrete adapters or storage adapters. Only binaries compose adapters.
- Only `hn-code-master` composes `hn-code-agent-script`; the frames of `hn-code-agent-frame-protocol` are private to that adapter and `hn-code-script-host`.
- Storage adapters never depend on application crates. `hn-code-client-cache-sqlite` implements ports owned by `hn-code-client-state`.
- `hn-code-client-state` has no tokio, transport, crypto or key-store dependency.
- Core crates never depend on client crates; client crates and `hn-code-gui` never depend on application crates or the core storage adapters.
- Binaries do not use `sqlx`; `hn-code-master` also leaves protocol and codec crates to `hn-code-master-endpoint`.

Dev-dependencies are exempt, so tests may use concrete adapters.

## The master

`hn-code-master` only composes. It resolves its settings (flags, then `HN_CODE_*` variables, then `master.toml` in the data directory), then:

1. starts the process reaper, then opens and locks the data directory (`DataDir::open`);
2. opens the file key store and `master.db`, builds the adapters (`SqliteSessionStore`, the blob factory over `blobs-fs`, `GitChangeTracker`, `LocalExecutor`, the kept project environments (see [Project environments](#project-environments)), the tools (see [Scripts](#scripts)), the provider factory that builds each profile's provider with its kind's adapter, and the `ModelCatalogs` catalogue sources) and passes them as `MasterPorts` to `MasterRuntime::start`;
3. starts `Endpoint` on the WebSocket listener, and `AdminSocket` on `admin.sock` (a local named pipe on Windows).

On SIGINT or SIGTERM (Ctrl-C, console close or shutdown on Windows) it stops the endpoint and admin socket, then calls `MasterRuntime::shutdown`, which drains every actor, waits for their physical operations and joins every task. The reaper stops last, because it ends the processes that dropped commands and scripts leave behind. A reaper that ends early stops the master.

While it runs, the master checks several times a second that `master.lock` at its path is still the file it holds locked. When the data directory was moved, deleted or replaced, the paths may belong to another master, so it does not drain: it logs the loss, drops every task as a crash would, ends the processes it started and exits with code 5. It leaves `stop.request`, `master.addr` and `admin.sock` at the path alone, and a master started on the moved directory recovers as after a crash. A lock file that cannot be inspected is only logged. Windows does not move a directory with open files, so there only a missing lock file counts.

`hn-code-master devices list` reads the devices from `master.db` (read-only while a master runs); `hn-code-master devices revoke <id>` revokes as the local CLI, which may revoke the last device. While a master runs it asks over `admin.sock`, and the endpoint closes that device's live connections; otherwise it takes the data-directory lock and writes `master.db` directly.

### Master configuration

`master.toml` holds `listen`, `endpoints` and `name`, and two optional tables over the compiled defaults of `RuntimeConfigParts::new` and `EndpointConfigParts::new`. Durations are whole seconds in keys ending in `_s`; every other key is a count, bytes or descriptors. Unknown keys, wrong types, values the `try_new` validation refuses (zero bounds or deadlines, `min_idle_ms` outside the protocol range), values beyond the binary's range caps, and inconsistent pairs stop startup with a `config` error naming `[table] key`.

- `[runtime]`: `max_open_sessions`, `nofile_per_session`, `nofile_reserved`, `max_executing_sessions` (at most `max_open_sessions`), `process_slots`, `actor_idle_close_s`, `idle_sweep_s`, `restart_backoff_s` (three waits), `restart_window_s`, `actor_shutdown_deadline_s`, `store_op_deadline_s`, `janitor_interval_s`, `trash_purge_per_tick`, `blob_gc_interval_s`, `blob_gc_grace_s`, `blob_gc_sessions_per_pass`, `blob_gc_lookups_per_pass`, `blob_gc_open_deadline_s`, `catalog_ttl_s` (how long a fetched model catalogue is fresh), `catalog_fetch_timeout_s` (one catalogue fetch), `catalog_min_refresh_s` (the least time between fetches of one catalogue, refreshes and retries included), `provider_cache`, `blob_max_bytes`.
- `[endpoint]`: `max_connections`, `max_unpaired`, `max_connections_per_device` (at most `max_connections`), `handshake_deadline_s`, `min_idle_ms`, `hello_deadline_s`, `unpaired_deadline_s`, `request_deadline_s`, `write_deadline_s`, `drain_deadline_s`, `max_inflight`, `max_subscriptions`, `outbound_frames`, `outbound_bytes`, `sub_backlog_frames`, `pairing_attempts`, `pairing_window_s`, `invalid_frame_limit`, `invalid_frame_window_s`, `max_staged_uploads`, `max_staged_per_device` (at most `max_staged_uploads`), `upload_ttl_s`, `upload_sweep_period_s`.

The session actor's `ActorConfig` and the tools' `FileLimits` keep their compiled defaults. The endpoint's shutdown deadline is its `drain_deadline_s` plus a fixed margin.

### Platforms

`hn-code-master` builds for unix and Windows (`nix develop .#windows --command scripts/check_windows.sh` cross-checks it and its execution crates with the mingw C toolchain). Commands, git and script helpers run in a contained process tree on both: a process group on unix, a job object (`hn-code-process-tree-base`) on Windows, where the child starts suspended and joins the job before it runs, and the job kills its members when stopped or closed. Windows has no graceful stop, so a stop always kills. Shell commands run under `/bin/sh -c` on unix and `cmd.exe /D /S /C` on Windows, so scripts use the master platform's shell syntax. The child environment is cleared and gets only `exec::STANDARD_INHERITED`, a per-platform allowlist without credentials (on Windows the system and profile locations such as `SystemRoot`, `ComSpec`, `PATHEXT` and `TEMP` that programs need to start), plus explicit entries. On Windows the admin channel is a local named pipe derived from the data directory, which rejects remote clients and must be the pipe's first instance; directories and key files inherit the parent's ACL because std exposes no owner or mode there, so only their type is checked; and the open-file limit check is skipped.

`MasterRuntime` (`hn-code-master-runtime`) on start checks the identity against the key store, reconciles the catalog against `sessions/*`, and starts:

- the **catalog actor**, the single writer of `master.db`: projects, the session index, devices, invites, profile metadata and the change feeds;
- the **attention feed**, derived from session status transitions (approvals waiting, turns finished or failed);
- the **session supervisor**, which opens session actors lazily, restarts a failed one with bounded backoff (then marks it unavailable), closes idle ones and drains them on shutdown;
- the **model catalogues** (below);
- the master resources: counted `session-active` permits, and the queue of each [model server](#model-servers). Process slots belong to the executor.

Every runtime command takes domain types and an `Actor` that the endpoint sets from the authenticated connection, never from a request body. Bounds and deadlines are `RuntimeConfig`, `ActorConfig` and `EndpointConfig` values.

## Session actor

Each session is one supervised `SessionActor` (`hn-code-session-runtime`), the only writer of its session database.

- **Open:** take the fenced `actor_lease`, verify the whole event chain, load the projections, and recover items that were running (below).
- **Loop:** `select! biased` over shutdown, the control inbox, child results and commit requests, timers, then the work inbox. Every step ends in at most one store transaction, followed by notifications. In-memory state is adopted only after the commit.
- **Children:** a turn runs `hn-code-turn-engine` as a child task; workspace and background items run as their own child tasks. A child sends records to the actor to commit and must hold the commit ack before any external effect (provider call, tool execution). Live deltas bypass the store.
- **Publication:** a durable change notifier for subscribers, an ephemeral delta broadcast, and a status watch for the supervisor's session index.
- Inboxes are bounded; a full one answers `busy` rather than waiting.

The pure logic lives in domain crates. `hn-code-session` plans each change against the `Session` aggregate and builds the commit; `hn-code-work-queue` owns items, lanes, resources and the scheduler; the actor commits through the `SessionDb` port and only then applies.

### Lanes

| lane            | concurrency                      | items                                                                              |
| --------------- | -------------------------------- | ---------------------------------------------------------------------------------- |
| control         | applied on receipt, never queued | Stop, rename                                                                       |
| turn            | one                              | turns, regenerate, edit-and-resend, policy changes, active-branch switches         |
| workspace       | one                              | `Execute`; not mode-gated                                                          |
| background(key) | one per key                      | `GenerateTitle` (auto-queued after the first finished turn of an untitled session) |
| subagent(id)    | reserved                         | refused as unsupported                                                             |

Policy and branch changes sit in the turn lane so they stay ordered with the turns around them. Steer turns are delivered into the running turn at the end of its tool round, which cuts a running script short,, or run as normal turns if none is left. Stop never clears the queue unless asked to (`Everything`). Queue edits (move, replace, steer, overrides, cancel) are checked against the item's own revision.

Item states: `Queued`, `Running`, `Stopping`, then one of `Succeeded`, `Failed`, `Stopped`, `Interrupted`, `Cancelled`, or `Delivered` for a steer item. There is no unknown outcome: uncertainty is `Interrupted` with `effects: possible`.

### Resources

| resource         | scope                                           | taken by                                                                                                              |
| ---------------- | ----------------------------------------------- | --------------------------------------------------------------------------------------------------------------------- |
| `folder`         | session; shared or exclusive, writer-preferring | each tool call by effect (reads shared, writes and processes exclusive); workspace items exclusive for the whole item |
| `process`        | master, counted                                 | `run_command`, `Execute`                                                                                              |
| `model`          | master, one queue per model server              | one provider round, not the whole turn                                                                                |
| `session-active` | master, counted                                 | one permit per session, shared by its running items; persons first, then groups; waiting work holds no share          |

`WorkSlots` (`hn-code-session-runtime`) holds the `model` slot and the share of `session-active` of a turn, summary or title, and fixes their order: the model first. Work that has to queue for the model gives its share back at that moment, so nothing that holds `session-active` waits for a model, and whoever has a model slot waits for `session-active` only behind work that goes on. A free model slot is taken with the share still held. Turns admit without `folder` and take it per tool call, so workspace items run between tool calls.

**A wait holds nothing that others need.** `Parking` (`hn-code-turn-engine`) counts who works on a script: the script itself and each of its calls. When none of them works and at least one waits for an answer, the turn is parked. It gives back its share of `session-active`, its `model` slot and the script's helper slot, and it holds no `folder` lock or `process` slot by then. After the answer it takes `session-active` and then the helper slot again; the next round asks for the model. This happens before anything else goes on. That wait has no deadline and costs no turn budget or tool deadline; Stop, shutdown and a closing session end it at once. While another call of the turn still runs, the turn is not parked. A new kind of wait goes through the same type.

### Model servers

A model server is the `scheme://host[:port]` that a profile's requests go to (`ServerAddress`). It is a row of its own in `master.db` with its settings (`ModelServerSettings` in `hn-code-catalog`): requests at once, the order of the queue and the time limit to the first token. Profiles with one address share it, whatever their model or key. A server on a private address starts with one request at a time and a long first-token limit, because it reads a long prompt slowly. A hosted service starts without a limit, because it limits its callers itself. `ListProfiles` returns the servers, `SetModelServer` replaces the settings of one.

`ModelScheduler` in `hn-code-master-runtime` holds one `SharedLine` per server for turns, summaries and titles of every session. The rules are plain data that gets the time (`Line`). Each request comes from an `Asker`: a group, an agent in it, and an origin (a person, work for another agent, or nobody). Today a session is a group of one, and every turn and summary comes from a person.

**To the end** (the default) changes hands only between turns:

- A turn keeps its slot between two requests. Two things take it away: a wait for an approval or the folder gives it up at once, and a tool that runs longer than `KEEP` lends it to the next in line for one whole turn. A turn that lent its slot keeps its place and goes on after that turn; one that waited joins the end of the line.
- At the end of a turn, work of a person goes first, in the order it came.
- Then the groups in line. A group keeps its place until it has had the model for one stretch, then it goes to the end. The agents of a group share the group's time by the same rule. A person's turn in between does not count as part of the stretch.
- A title ranks as if it had joined some minutes later, so it goes last.
- Nobody waits for ever. Once persons have had the model for a stretch longer than those in line behind them, the first in line gets one turn, and so on.

A stretch is ten times what a change of conversations costs, and at least `SHORTEST_STRETCH`. `SwitchCost` measures it from the time between a sent request of a turn and the first piece of its answer: the median after other conversations used the server, less the median when it read the same conversation last. Until there are enough of both, a stretch is `UNMEASURED_STRETCH`. With several slots, a request that may or may not find its conversation in memory is not counted. A new limit starts the measurement again, and so does a restart of the master.

**Take turns** puts a session at the end of the line again for each request.

`session-active` uses a `SharedLine` too, with the same order and no slot kept between two pieces of work.

A running request is never interrupted, also not by a lower limit. Time in the queue counts against no deadline and no budget, and Stop ends the wait at once. While work waits, `TurnProgress` or `SummaryProgress` carries the phase `queued_for_model` and how many requests go before it, for every subscriber. With a model slot but no free `session-active` permit the phase is `waiting_for_resource`.

### Turns, tools and approvals

The turn engine runs provider rounds (streamed through the `ModelProvider` port) and tool calls until the model stops, a bound is hit, or the turn is stopped. Provider deadlines (first event, idle gap, whole call) and the turn's active budget are bounded; tool rounds and calls have no count limit; approval waits do not count against the budget.

**A reply that is cut off ends the turn.** When a reply reaches an output limit, or the provider's content filter stops it, `TurnFinished` has the outcome `CutOff` and a `ReplyCut` that says what cut it, how many tokens it used and whose limit that was. Nothing is retried. Text written so far is kept, unfinished tool calls never run, and the queue item fails with `output_limit` or `content_filter`, so it can be retried. The next turn opens with a note, so the model knows that its reply is not whole.

**Room for a reply.** A profile's output limit is always sent as it is. Without one, `ContextBudget` keeps a share of a known window free for the reply and computes what the request leaves free, with a cautious estimate until a provider reported a token count for the same context root, profile and model, in this turn or an earlier one. `hn-code-agent-openai` sends that room to a self-hosted server (a private address or network name). Hosted services and OpenRouter get no limit, because a value above a provider's maximum is refused or excludes the provider. With an unknown or nearly full window no limit is sent.

Tools declare effects: `read_workspace`, `write_workspace`, `run_process`, `network`, `external`. Reads are always allowed. `ask` and `plan` allow only read-only calls; in `agent` mode every other effect needs a session allow-rule or a durable approval. An approval is an `approvals` row plus an `ApprovalRequested` event; the first answer from any client wins, and "remember" adds an allow-rule in the same commit. Approvals have no timeout unless the session policy sets one. A rule that could never apply, such as a read rule, is refused when it is added.

Before policy decides, `Tool::prepare` rewrites a call's arguments to one form: an absolute path inside the project becomes relative, and a `cwd` that names the project folder is dropped. It may add arguments the model cannot set, since the schema refuses them: `write` records the content it would replace as `base`, and `run_command` marks a command that names the session's scratch folder with `uses_scratch`, which gives it an opaque policy subject. Policy, the log, approvals and the tool all see that form. A call it refuses is not recorded and asks nobody.

`Tool::prepare` may also return the change a call would make. An approval stores it as `proposed_diff`: a bounded `DiffSummary` in the event and the row, and the whole diff as a blob. A diff that is too large to store is left out. `write` proposes its real diff. It compares the file with `base` again under the exclusive `folder` lock, so an approval covers only the change it showed.

**Session defaults** are stored once on the master (`SessionDefaults` in `hn-code-catalog`, read and replaced with `GetSessionDefaults` and `SetSessionDefaults`): the mode, the default model profile, and whether editing and running commands ask or are allowed. `CreateSession` fills a mode or profile it omits from the defaults, and the master writes the allow-rules the defaults grant into the session's genesis commit, so the session starts complete in one operation. A session never changes when the defaults do. A new master starts with `agent` mode and both permissions allowed.

### What a model request holds

`turn_engine::assemble` builds each request from stored rows: the system prompt, the tool, then the context root if there is one, then the turns after it. While a conversation grows, every request starts with the exact messages of the one before it, so a provider can reuse its cache. This holds until another root takes effect or another model answers. No turn is ever left out: when the space runs out, a summary makes a new root. It rests on these rules:

- **The system prompt does not depend on the mode.** A note tells the model its mode, in the first turn of the request and in each turn whose mode differs from the turn before. It grants nothing; `Policy` decides. Only the note for `plan` mode mentions `propose_plan`.
- **Every turn keeps its notes.** A turn after a failed, stopped or interrupted one says how that one ended, in every later request too. The notes of a turn and the user's message form one user message, because some chat templates refuse two in a row.
- **Each kind of text has a fixed limit.** How much of a long user message or a script's output is included never depends on the space left. The script itself goes back whole, also when its arguments are stored as a blob. A turn is included whole or not at all.
- **A step that cannot go back exactly becomes text.** When a step came with a `ReplayState` and one of its calls was refused or omitted, or the state or a script cannot be read, its calls and results are sent as a plain note instead of as tool calls. A step without such state keeps its tool calls; the arguments of a refused call, and those of a script whose blob cannot be read, are replaced by a placeholder.

### Scripts

The model is offered one tool, `run_script`, which runs Python in the sandboxed `hn-code-script-host` helper. The workspace tools exist only as calls inside a script (`await tools.read_file(path=…)`), so many calls cost one round and the model sees only what the script prints. `ToolComposition` joins the native tool registry with this one delegated tool; `MasterInfo` lists both. The system prompt declares every tool as typed Python, whatever the mode.
The model may also send a `short_description` of the script with its source: a terse action phrase shown to the user in place of the source's first line. It rides in the call's durable `ToolSubject`; a missing description falls back to that line.

- **Every inner call is governed.** It is a durable child call of the script with its own mode check, allow-rules, approval, `folder` lock and record. `run_script` itself grants nothing. A denied approval, or one that times out, ends the script; no exception handler can catch it.
- **Effects start only when they are awaited.** A call that writes or runs something starts when the source proves the script awaits it: directly, or as an argument of an awaited `asyncio.gather`. Anywhere else it never starts, and a script that waits for such a call fails with an explanation. Reads start at once and run at the same time.
- **The source is checked first.** The helper type checks a script against the tools the mode allows; a finding means nothing ran. A call of a tool the mode refuses is such a finding and says so. The policy check of each inner call stays the real guard.
- **Results are data.** A tool declares the fields of its result in a `ToolSignature`: scalars, and lists of flat records such as the matches of a search. The script gets them as a dict and never has to parse text; the text that clients show is stored beside it. Every result has `call_id`, `truncated` and `reason`. The number and size of list items are bounded: a tool cuts its own list and says so, and a result over the bound is an error.
- **Failures are explicit.** A failed call raises and stops the script, also inside `gather`. A script may catch the error and go on; its result then names the failed calls and why they failed, and any results that were cut.
- **Nothing is undone.** Calls that ran keep their effects when the script fails later. `store` values are kept only if the script succeeds.
- **Every result is kept.** `ToolCallCompleted` stores the fields of a result next to its text; fields too large for the event go to a blob of the session. `recall(id)` rebuilds the same dict without running the call, in this turn and in later ones of the same branch, also after a failure, a stop or a restart. It takes the start of an id, and gives the printed text of a script. A call that was cut short gives the text it wrote, marked as truncated. `recent_calls` finds ids and `read_output` pages a text too long to recall.
- **The model is told what it can recall.** A script's result names the commands whose output the model did not see, and after a failure the calls that finished. When a stop or a crash ended the script, the note at the start of the next turn names them. A recalled result that may be out of date is marked with its age and how many edits and commands ran since.
- **Data of unknown form is looked at first.** `shape(value)` in a script returns a description of about 1 KB: fields, types, kinds of lines, odd values. A script prints it with the call id, and the next one works on `recall(id)`, so the command runs once. It runs in the helper, on the script's computing time and with a fixed amount of work, and samples larger data. A value whose copy would not fit the helper's memory raises a `ValueError` before it is copied.
- **The host adds a form by itself** after a script that failed on its data, or printed nothing or an empty list, for at most two results it names. The master describes the stored text off its async threads within a fraction of a second, or not at all. This form shows only names, types and counts, never text values or numbers, because the script did not choose to show them; a field name can still come from the data. Its lines are marked, and it is left out after a denial or a stop, or when the summary has no room.
- **Endings.** Stop, shutdown and the turn's deadline kill the helper, cancel reads and commands, and let a started file change finish. A steer message ends the script at its next call.

`ScriptTool` (`hn-code-agent-script`) starts one helper process per script, found beside the master executable, with no environment, in the empty private `script-host/` directory. Its helper slots are shared by all sessions, first come first served, and separate from the command slots; a script that finds no slot in time reports so without having run anything. A slot is the right to work: a parked script gives it back while its helper process stays open. The number of open helpers has a much larger bound of its own, and a script over it is refused at once, before anything ran. Source size (`MAX_SCRIPT_SOURCE_BYTES`, counted without JSON escapes), computing time, memory, output and nesting are bounded. A script stuck in native code is killed after its computing time and a short grace.

Master and helper compare a build identity before a script runs. When the helper is missing, or belongs to another build, the turn fails with an internal error that says to reinstall; no call has run. Once the helper is repaired the next turn works, without a master restart if only the helper was wrong.

Each session's physical work is counted in `PhysicalOperations`, which outlives the actor; `OperationIndex` finds it for the script tool. A helper's operation ends, and its place among the open helpers is freed, only when the process is reaped and its process tree is empty. If its invocation is dropped, `TreeReaper` finishes that job. Until then the session starts no new work and cannot be deleted. A helper ends by itself when its master disappears. A process that leaves its process group, and commands still running when the master is killed, are outside this guarantee.

The sandbox is the language's: a script has no network, processes or environment of its own, and it reaches files only by asking the master. Commands it runs through `run_command` are ordinary commands and are not sandboxed.

Scripts use files with normal Python (`open`, `pathlib`, `os`). The helper never opens one: it sends a `File` request, and `agent-script` answers it through the `ScriptFiles` port. A helper has one state or file request open at a time; a wrong id or stage closes the conversation. `Path.write_text` on a project file becomes a `write` child call, with the same approval, diff and record as `tools.write`. Every other change of the project, such as `open(p, "w")` or `unlink`, raises an error that names what to use instead. In the scratch folder these work and take effect at once. `glob` and `os.walk` read one listing of the whole tree and match it in the helper; one that does not fit the helper's memory raises an error. File names that are not UTF-8 are listed with replacement characters and cannot be opened.

The master checks every request itself:

- **Access.** `SessionFiles` (`hn-code-session-runtime`) implements the `ScriptFiles` port of `agent`. A script can read the project and the session's scratch folder, and change scratch in `agent` and `plan` mode: the change type cannot name a project path. In `ask` mode it changes nothing. The size, listing and time limits are in `ScriptFileLimits`. A listing over a limit is an error and never a part of the list; it includes what git ignores. File requests take no `folder` lock and leave no events; `ChildDigest` counts them.
- **Confinement.** One implementation in `hn-code-folder` serves the tools and the scripts. No path or link leads out of the folder it starts in, and `.git` and the data directory are refused in the project.
- **Changed files.** What a script saw of a file counts for the whole branch. The `ReadLedger` holds the content digest of every file that a script read, by itself or with `read_file`, or changed with `edit` or `write`; commands and searches do not count. `write` refuses a file that is no longer as the branch last saw it, and the script has to read the whole file again. A file the branch never saw may be overwritten. When a script ends, also a failed one, `ToolCallCompleted` names a blob with the list (`SeenFiles`); a turn starts from its parent's list, so undo, other branches and restarts need nothing else. A summary or a fresh start keeps the list, because what the model still knows comes from those versions. A script that was cut off leaves the list marked as incomplete: any file that is not on it then has to be read before it is replaced.
- **Scratch.** The folder is made on first use, shared by all branches and never rolled back. Commands find its path in `HN_CODE_SCRATCH`. Script writes stop at a size limit and while the disk is almost full, since that would also block the session's commits. Commands are not limited, and Windows does not report the free space.
- **Clients read scratch.** `ListScratch` pages through one folder and `ReadScratch` reads a file in chunks, at any time and for archived sessions too. `MasterRuntime` serves them beside the session actor, on blocking threads, with a deadline and a bound on how many run at once. Every chunk carries a stamp of the file's version, and a chunk of another version is refused, so a client never shows a mix of two; `ScratchFile` (`hn-code-client-state`) then starts over a bounded number of times. No path or link leads out of scratch, no message changes it, and nothing reaches the event log.

### Project environments

Commands get the baseline environment (`exec::STANDARD_INHERITED`) unless a project has an active captured environment. One is made in separate steps, each a client request: configure a flake dev shell and its declared input files, inspect what a capture would read, capture, activate. `flake.nix` and `flake.lock` always belong to the inputs.

- **Capture.** `NixEnvironments` (`hn-code-env-nix`) reads the inputs from the current git commit, refuses dirty or unpinned ones, and evaluates and builds the dev shell from that snapshot alone. The project's Nix code runs only then, and only for the source identity the request names. `shellHook` never runs.
- **What is kept.** Only a fixed list of variables, with `PATH` from the dev shell alone; a value that looks like a credential refuses the capture. Clients, events and logs get names and identities, never values.
- **Use.** Only `run_command` uses an active environment. Script helpers and `hn-code exec` keep the baseline. `HN_CODE_SCRATCH` is added to it and does not count towards its identity. Each call checks that the declared inputs still match the captured source, unless the user accepted a changed one. A call that cannot use the environment ends as `environment_changed` before it is requested; nothing falls back to the baseline.
- **Identity.** An `EnvironmentIdentity` covers the source, the system, the dev shell and the variables. The records of a call and its approval name it, and a remembered command rule applies only under the identity it was made with. A call approved under one identity never starts under another.
- **Clients** see a summary of each project's environment in the pushed catalogue. The details, such as why a capture failed, are read on request, and polled only while a capture runs (`ProjectEnvironmentView::next_read`). A client finds staleness by comparing an inspection with the active capture.
- **Without Nix** the master runs as usual, and only captures are refused. Windows has no captured environments.

### Model providers

A profile has a closed provider kind (`ProviderKind` in `hn-code-catalog`): `openai` for any OpenAI-compatible chat-completions endpoint, or `openrouter`, whose `OpenRouterSettings` carry fallback models and upstream routing (order, allow and ignore lists, data policy, quantizations, sort, price caps). Both kinds share `ReasoningConfig`: provider default, off, an effort or a token budget, and whether reasoning text is returned. A profile's `ContextWindow` holds its size together with its `WindowSource`: typed by a user, taken from the model catalogue, or reported by the model server. The client that fills in the size sets the source, and `ModelTarget::window_after` in `hn-code-client-state` decides what remains of it when the model or address changes. Without a window, requests are limited by `DEFAULT_CONTEXT_BYTES` of `hn-code-turn-engine`. `hn-code-agent-openai` and `hn-code-agent-openrouter` implement the `ModelProvider` port; `hn-code-agent-http-base` holds their shared HTTP plumbing (bounded SSE framing and bodies, cancellation, status classification) and owns the `reqwest` dependency. Adapters set no deadlines of their own, never retry, and do not follow redirects, so a key reaches only the configured endpoint.

Per round, a provider streams, besides blocks and tool calls:

- `Served`: the model and upstream provider that actually served the round, which differ from the request when OpenRouter falls back. The session records it on `ModelCallCompleted`.
- `ReplayState`: opaque provider state (OpenRouter's merged `reasoning_details`) that must go back with the round's assistant message. It is recorded with the round, inline or as a blob, under a `ReplayFormat` tag; context assembly attaches it only when the tag matches the provider's `ProviderCaps::replay_format`, so switching to a provider kind without it drops it. It never goes out with changed calls.
- `Usage`: input, output, reasoning and cache tokens, plus `cost` and, for a router, `upstream_cost`, both in `PicoUsd` (`hn-code-money-base`, the one owner of money values: whole pico-USD in a `u64`, parsed exactly from provider decimal text). An unreadable cost is recorded as unknown, never guessed.

A provider account that cannot pay is the `Billing` error kind and failure class.

### Model catalogues

`MasterRuntime` keeps one in-memory catalogue cache per provider kind that has a `ModelCatalogSource` registered in `ModelCatalogs` (today OpenRouter, whose `OpenRouterCatalog` reads its public model list without a key). A snapshot is fresh for `catalog_ttl_s`; one fetch at a time runs as a task of the catalogues' own task owner, bounded by `catalog_fetch_timeout_s` and spaced by `catalog_min_refresh_s`, and is cancelled and joined on shutdown. An expired snapshot, or one whose refresh failed, is still served, marked stale; with no snapshot yet a failed fetch is `ModelCatalogUnavailable`. `list_models` filters a snapshot by text and required parameters and pages it with a token bound to the snapshot's generation; a page that names an older generation restarts from the beginning. So is a kind without a source. Catalogue prices are `Price` values: free, fixed or dynamic.

Paired clients use `ProbeLocalModels` for pre-save discovery and `ListLocalModels` to check a saved profile revision. A pre-save check accepts an IP-literal loopback address on the master host with the standard OpenAI-compatible API path. It reads the endpoint's model list within the interactive deadline. The address and optional bearer key are used only for that request. The adapter bypasses proxies and redirects. A client disconnect or request cancellation drops the in-flight probe, and no profile or catalogue entry is written.

### Plans

In `plan` mode the model investigates with read-only calls and a script ends the work with `propose_plan(title, plan)`. The plan is a text or the `Path` of a file in scratch, where the model can draft and edit it. In another mode the call fails and says why.

- **A plan is saved with the success of its script.** The turn engine checks the title and the text and holds the plan until the script ends (`StagedPlan`). The actor commits `PlanProposed` directly before the script's completion, in one transaction. A script that fails, is stopped or is overtaken by a steer saves nothing. A script proposes at most one plan. For a file, `agent-script` reads the text through the `ScriptFiles` port when the call is made; the plan keeps that text, and later edits of the file do not reach it.
- **Where a plan stands is computed, not stored.** `Session::plan_standing` looks at the active branch: a newer plan there supersedes an older one, and an accepted plan counts as accepted while its work waits, runs or is on the branch. After going back to the planning turn, the plan is open again.
- **Only `SessionHandle::respond_plan` decides.** It needs an idle session, an empty turn lane and the leaf the user saw; the first answer wins, and a refusal (`PlanRefusal`) names the reason and, for an earlier decision, who made it. Accepting commits `PlanDecided`, the change to `agent` mode if the session is in another one, and a `carry_out_plan` item in one transaction. Nothing a script does can reach this. No client can call it yet.
- **The work starts in one of two ways.** `Continue` goes on after the conversation. `Fresh` makes a context root from the plan, so the model reads the plan alone; earlier results stay within reach of `recall`. In both cases the turn's note holds the instruction and what the user added. Retry, regenerate and edit-and-resend repeat the start of the turn they replace. An item whose conversation changed before its claim fails as `rejected`, and the plan can be accepted again.

### History and recovery

A session's history is one linear hash chain (commit order). The turn tree lives in the payloads: each `TurnStarted` names its parent and the turn it supersedes, and `ActiveBranchSet` records the shared active branch. Regenerate, edit-and-resend and retry create sibling turns; nothing is mutated.

What a request reads is stored beside the tree, which never changes for it. A **context root** (`context_roots`) replaces everything up to an anchor, a turn or one of its rounds, with one text: a summary or an accepted plan. Every turn stores the root and the automatic-summary hold it began with (`entry`) and the ones a follow-up uses (`exit`), and `TurnStarted` and `ModelCallStarted` name the root in effect. `TurnTree::inherited_start` is the only place that decides them: a follow-up takes its parent's `exit`, and a turn that replaces another takes that turn's `entry` and plan, however it ended, a cut-off reply included. A turn that carries out a plan from scratch is the exception: it names a root of its own, made in the same commit. Validation refuses an event that names anything else. No root means the whole branch.

`ContextRootCreated` makes a root, either after the idle leaf or between two rounds of the running turn, and `ContextRootSelected` returns to an earlier one. Both change only the turn they name, so other branches keep what they read. The anchor must lie on the branch, cover more than the root before it, and come before the place where the root is made; kept messages must be covered and in order. `SessionDb::read_context` walks from the leaf up to the anchor and returns the root, its kept messages and all turns after it, whatever their size.

`turn_engine::measure` tells how full the model's window is. It renders the same request as `assemble` and starts from the tokens the provider reported for the newest request with the same root, profile and model. `ContextUsage::summary_due` is the only check for whether a summary is due.

**A summary** is written by the session's own model when a user asks for one (`TurnPayload::Summarise`, an item of the turn lane, so it waits for running and earlier work). It goes through these steps:

- `plan_summary` reads the branch beside the actor and calls no model. It refuses for free when there is nothing new, when a summary would be as long as what it replaces, or when work that no person started would need the question below. The item then ends as `rejected` with the reason, and no run is recorded. A refusal, a summary that could not be written and other refused changes of the session leave its status as it was: only a failed response, workspace action or an interrupted item puts it in `error` (`error_of` in `hn-code-session`).
- `ContextSummaryStarted` and the item's claim are one commit. Then a child of the actor writes. `Whole` sends the next request as it is, with one message at the end, so the provider's cache counts. `ToAnchor` leaves out the newest step, and `Transcript` reads the conversation as plain text in parts. A smaller one is used only when the larger does not fit or was refused for its size.
- When the answer is cut off, is empty, lacks a heading or calls a tool, the model is asked once more. A provider error, a stop, or a summary that is no shorter than what it replaces ends the run.
- The end is one commit too: either `ContextRootCreated`, which carries the text and the cost, or `ContextSummaryFailed`, which changes nothing that requests read. After a crash or a shutdown the run is closed as interrupted and never repeated by itself.

The newest step stays word for word, and so do the newest messages that fit their share. Kept messages are only what a person wrote: a plan, the note that starts work on it and the notes of the system are never among them (`Keep` in `hn-code-turn-engine`). The root's text says that the conversation was summarised, and names `recall`, which still reaches every result. A turn's notes join its first message only when the user wrote that message (`RenderedTurn::opens`); otherwise they are a message of their own, so no message sent before changes.

**An automatic summary** belongs to the turn that needs the space, and `make_room` in `hn-code-turn-engine` decides on it before each round, the first one included:

- It is due when a summary's share of the input limit is all that is left (`summary_reserve`). It is written by the turn's model, in the model slot the round holds and with one message at the end of the request, so the provider's cache counts. In the middle of a turn the new root also covers the turn's older rounds.
- It runs only when it frees at least that share, so one summary cannot be followed at once by another. While a hold applies (`AutoHold::UntilFull`), it waits until the space is really full. When the space is full, half the share is enough.
- When it fails while there is space, the turn goes on without it, and the next one is tried when the conversation grew by half the share. When there is no space, the turn fails with `summary_failed`. Stop ends the summary and the turn.
- When the provider refuses a request for its size, the turn writes a summary with the cause `Overflow` and sends the request once more. A second refusal in a row ends the turn. When only an earlier turn was refused and nothing is left to summarise, one more request is sent, so a session is never blocked for good.
- When nothing can free enough space, the turn fails with `context_too_large` and says whether the message, the whole conversation or the model's window is the reason.

When the session was switched to a model that cannot hold the conversation, the next message or `/summarise` waits, and a person says which model writes the summary: the one that read the conversation last, or the new one, which reads it in parts. The question is asked while the item is still queued, so the wait holds no lock, no place to run and no place at a model server, and survives a restart. `SummaryChoiceAsked` puts the session in `awaiting_choice`; the first answer wins and every later one is told whose it was. There is no timeout. The question is withdrawn when its item goes away, when the session goes to another model, when the conversation changed or when it fits after all, and asked anew if it is still needed. What each answer would send and cost is worked out when a client reads the question (`WriterOutlook`), and never stored. An answer holds until a root is written on that line or a run that used it fails. Work that no person started is refused instead of asked. When the estimate was wrong and the new model refuses the first request, the turn fails and its retry asks. A message can also go to the previous model with an override of its profile, which withdraws the question.

Undo and redo are `TurnPayload::SelectContextRoot`, an instant item that must name the active leaf. It selects a root the current one replaced, one made in that turn, or the one the turn began with. Going back sets the hold for automatic summaries (`AutoHold::UntilFull`) and also changes the turn's `entry` when the root opened the turn, so regenerating it does not bring the summary back.

`hn-code-client-state` rebuilds runs and roots from the events (`SummariesView`). `SessionView::undo_root` and `redo_root` name the choices to offer, and `SessionView::total_usage` is the one place that adds up what a session used, summaries included. `SummariesView::marks` gives the place of every marker, so all clients show them at the same one; the wording is in `hn-code-client-present`.

`plans` and `plan_decisions` are filled from `PlanProposed` and `PlanDecided`, and `context_summaries` (one row per run) from the events above. `summary_choices` is filled from `SummaryChoiceAsked` and `SummaryChoiceResolved`. All of them are projections, so a rebuild empties them and refills them from events.

On open, an item found running is closed as `Interrupted`: open blocks are aborted, a running tool call and a pending approval are closed as interrupted, and `effects` is `possible` exactly when an execution attempt had started. Nothing is re-run automatically. A claim (`Queued → Running` with its start record) and a completion (final events with the item's terminal state) are each one transaction.

Sessions work directly in the project folder, the user's own checkout. Nothing is copied, branched or committed, and no delete, recovery or cleanup path touches the folder. Sessions of one project are not isolated from each other: the `folder` lock is per session, and clients say when another session is at work in the same folder.

Before a turn's first write or process, `hn-code-folder-git` snapshots the folder into a private index and object directory under `sessions/<id>/changes`; at the end of the turn the difference is recorded on `TurnFinished`. The user's index, refs and stash are never written. The record covers everything that changed during the turn, edits made by others included; ignored files are left out, and an interrupted turn records nothing. A project must be a git repository outside the master's data directory, and the file tools cannot reach a data directory that lies inside the project.

## Storage

Every SQLite database is opened through `hn-code-storage-base::open_sqlite`, which applies the connection pragmas, checks `application_id` and runs the crate's numbered migrations. Each schema crate owns its migrations and checked `.sqlx/` query metadata; all queries use the compile-time checked `sqlx` macros. Stored rows convert explicitly into validated domain values; a row that fails validation is reported as corrupt.

### Master data directory

`HN_CODE_DATA_DIR`, else (on Windows) `%LOCALAPPDATA%/hn-code/master`, else `$XDG_DATA_HOME/hn-code/master`, else `~/.local/share/hn-code/master`. Directories are created private to the user, and the master refuses to start on insecure permissions or when another master holds `master.lock`.

| path                                        | contents                                                                                                                                                                        |
| ------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `master.lock`                               | the exclusive process lock                                                                                                                                                      |
| `master.toml`                               | optional settings: `listen`, `endpoints`, `name`, `[runtime]`, `[endpoint]` (see [Master configuration](#master-configuration))                                                 |
| `admin.sock`                                | local socket for `hn-code-master invite` and `devices revoke` (unix; a named pipe on Windows)                                                                                   |
| `master.db`                                 | `hn-code-master-sqlite`: metadata, projects, the session index, devices, invites, model profiles and credential versions, project environments, tombstones, idempotency records |
| `keys/`                                     | `hn-code-key-store` file backend: the master's Noise identity and provider API keys                                                                                             |
| `sessions/<id>/session.db`                  | `hn-code-session-sqlite`: session metadata, the actor lease, the event chain, projections, the work queue, execution attempts, blob references, idempotency records             |
| `sessions/<id>/blobs/`, `uploads/`, `logs/` | `hn-code-blobs-fs`: content-addressed blobs, staged uploads, process output spools                                                                                              |
| `sessions/<id>/changes`                     | scratch for the running turn's change record                                                                                                                                    |
| `sessions/<id>/scratch`                     | files of the session's scripts and commands, private to the master's account; made on first use                                                                                 |
| `environments/`                             | `hn-code-env-nix`: the captured project environments, and the links that keep their store paths from garbage collection                                                         |
| `script-host/`                              | the empty working directory of the script helpers                                                                                                                               |
| `tmp/`, `trash/`, `quarantine/`             | sessions being created, deleted session directories the janitor purges, orphan directories startup could not adopt                                                              |

One session database represents one session; global indexes belong to `master.db`. Session rows in `master.db` are an index the actors keep up to date, and startup reconciles it against `sessions/*`. Deleting a session is resumable: the directory moves to `trash/`, and the index row goes last. The janitor opens closed folders before it removes them. An entry it cannot remove holds up no other and is tried again at the next tick.

### Events and blobs

A durable event is an `EventRecord` (`hn-code-event-records`): a header (format, session, sequence, previous hash, event id, time, actor, kind, flags) and the canonical postcard body of one registered kind. The encoded bytes are stored, hashed (`EventHash::of_record`) and sent to clients unchanged, so every reader verifies the same chain with `hn-code-event-log`. Bodies are frozen per kind from 1.0 (until then a change is deliberate, updates the encoded-body snapshot and wipes stored sessions), the `u16` kind registry is append-only, status codes are open, and evolution goes through each body's `ext` tail. A record of an unknown kind keeps its bytes and still verifies.

An event fits in `MAX_EVENT_BYTES`; larger content (attachments, large tool arguments and output) is stored as a per-session content-addressed blob and referenced by digest.

### Client config directory

`--config-dir`, else `HN_CODE_CONFIG_DIR`, else the platform config directory (`~/.config/hn-code` on Linux). The CLI and the GUI share it:

- `client.db` (`hn-code-client-cache-sqlite`): the master registry, the durable outbox of unconfirmed changes, cursors, the catalog cache, cached sessions and verified event records of every master. Both clients may have it open at once; one store thread owns the connection.
- `keys/`: this device's Noise key for each master (`hn-code-key-store` file backend). Keys never enter `client.db`.
- `gui-state.json`: the GUI's layout, settings and composer choices.

## Protocol

The protocol has four layers, each owned by its own crates.

1. **Transport** (`hn-code-transport-server`, `hn-code-transport-client`): WebSocket binary messages bounded by `MAX_MESSAGE_SIZE`. The master listens on plain `ws://`; a client may also dial `wss://` through a TLS proxy. Transport owns I/O, limits, close and timeouts only.
2. **Secure channel** (`hn-code-secure-channel`): Noise XX (`NOISE_PROTOCOL`) with a prologue of a fixed channel-family label and the target `MasterId`, so a client that reaches a different master fails the handshake. Each direction carries strict sequence numbers; replay or reorder closes the channel. Plaintexts are bounded by `MAX_PLAINTEXT_SIZE`.
3. **Frames** (`hn-code-protocol`): every plaintext is one frame, a fixed `FrameHeader` (kind, correlation id, subscription id, flags, length) and a body. The bootstrap kinds `Hello`, `Welcome` and `Reject` are always JSON; `Hello` offers protocol versions (`PROTOCOL_VERSION`) and codecs, and `Welcome` fixes the codec, the connection limits and the capabilities. After that every body uses the negotiated codec: `hn-code-codec-postcard` (strict canonical decoding, preferred) or `hn-code-codec-json` (diagnostic). Decoding untrusted frames always goes through a `Codec`, which checks header, size and `Validate` bounds.
4. **Messages**: passive DTOs with public fields, grouped by family in the `Kind` registry: connection (ping, goodbye, cancel, capabilities), pairing and devices, catalog (projects and sessions), master info (`MasterInfo` lists the provider kinds, modes and tools), profiles and model catalogues (`ListModels`, `ModelPage`), work and queue, approvals, subscriptions, pushes, live deltas, blobs and scratch files. Workspace reads are reserved until their design gate opens.

Requests are multiplexed by correlation id under an in-flight cap; `CancelRequest` is best effort. Mutations carry an idempotency key, and replaying a key returns the original answer. Failures are `Error` frames whose wire code comes from one function, `wire_error` in `hn-code-master-endpoint`; durable outcomes (a failed turn, a stopped item) are events, never RPC errors.

Subscriptions (catalog, session events, queue, attention) replay from the client's own cursor, then go live. A lagging subscriber is reset rather than buffered without bound, and the client resubscribes from its cursor. Live deltas (block text, tool-argument text, process output, turn phase) are lossy and marked by gap frames; the committed events are authoritative. Blobs are read in chunks and uploaded through resumable staged uploads.

## Clients

- **`hn-code-client-state`** is sans-I/O: `ClientState::handle` takes the time and one `Input` and returns `Effect`s. It owns Hello/Welcome, correlation and request deadlines, heartbeat and reconnect backoff, the outbox, subscriptions and cursors, chain verification with `hn-code-event-log`, and the projections. The `view` module is the only part UIs build on and names no protocol DTO.
- **`hn-code-client-runtime`** drives it: one state-owner task holds the `ClientState` and performs its effects, one connection task per live master runs the WebSocket and Noise channel with the pinned master key, and one store worker performs every `client.db` write in order on the blocking pool. UIs use a cloneable `ClientHandle`: intents in, bounded `RuntimeEvent`s out, and immutable `ClientSnapshot`s for reading.
- **Outbox:** each mutation keeps one idempotency key across every send, so a change survives reconnects and restarts and is applied once. A change that carries a secret is never stored in it.
- **Multi-master:** one runtime serves every registered master. An unreachable master's sessions are shown from the cache, marked offline.
- **`hn-code`** (`hn-code-cli`): subcommands for scripting (`--json`, stable exit codes), and without a subcommand the inline TUI. `hn-code-tui-inline` is a hand-written renderer: finished history goes to the terminal's native scrollback and only a short live region is redrawn. When stdout is not a terminal the CLI uses a plain sink.
- **`hn-code-client-present`** holds the wording every client shares: labels, failure messages with what to do next, tool-row verbs, queue phases, Setup and permission texts. It is plain functions over the view types, with no UI dependency, so the CLI, the inline TUI and the GUI describe the same state in the same words.
- **`hn-code-gui`** (iced) renders the same view types: a session sidebar, a tiling dock of panes, a command palette and settings. Screens are built from shared components under `ui/`, components from design tokens under `theme/`, and text comes from `hn-code-client-present`; `scripts/gui_conventions.py` enforces the first two (see [gui.md](gui.md#design-system)). Behaviour lives below the GUI: it submits `Intent`s and renders what the snapshot says. Its screens are Setup, New session, session defaults, masters and devices, model profiles, session settings and the panes (conversation, queue, activity).

First-launch and model setup belong to the executable clients. Starting a local
background master is a process operation shared through `hn-code-process-base`;
connecting to it still redeems a normal invite through the client runtime. A
remote master uses exactly the same pairing flow. Model setup reads the master's
provider capabilities and model catalogue and creates a profile through the
existing client intents (`ListModels` and `AddProfile` on the wire). Clients
never write master storage directly or introduce domain dependencies into the
client crates.

Both clients compose the same operations, each with its own outcome. The CLI
wizards run `RegisterProject`, `CreateSession` and, for session settings,
`GetSession`, model/mode offers and `SetPolicy`. The GUI's Setup and New
session screens run one ordered launch: `AddProfile` when a model is new,
`RegisterProject` when the folder is new, `SetSessionDefaults` to point the
defaults at the model, then `CreateSession`. Each step keeps its own
idempotency key, so a retry repeats only the failed step; a project that was
registered stays registered if a later step fails. Policy changes execute
through the existing turn lane, so enqueue acceptance is reported separately
from application. Since session details do not expose the current approval
timeout, session settings offer keep/set/unlimited without inventing a current
value.

Sharing a connection means creating a fresh `CreateInvite` through the connected
master, from either client. The resulting link retains the normal expiry,
single-use, pinned-key and secret-handling rules; an endpoint URL alone does not
authorize a new device.

## Security

- **Identity.** The master's Noise static key lives in its key store. `MasterId` and `DeviceId` are domain-separated SHA-256 fingerprints of the static public keys (`id-base`). A client keeps one device key per master and pins the master's static key from the invite; the master authorizes a connection by its exact static key, which must belong to a recorded, unrevoked device.
- **Invites.** An invite is created by a paired device (`CreateInvite`) or locally by `hn-code-master invite` (through `admin.sock`, or offline when no master is running). It is single use and short-lived, and carries the master key, invite id, code, endpoints and master id as a `hn-code://pair?…` link. The master stores only a salted hash of the code; the code is never logged or stored in plaintext, and the client never stores the link. Wrong codes burn a limited number of attempts on that invite.
- **Pairing.** An unpaired connection is admitted under its own connection cap, deadline and token buckets per peer key and source address, and may only `Pair` (and ping). On success the device is recorded, the invite is marked used and the connection is upgraded in place.
- **Devices.** Devices can be listed, renamed and revoked. Revoking closes every live connection of that device with `Goodbye{revoked}`, and its later `Hello` gets `Reject{unauthorized}`. A paired client cannot revoke the master's last active device; only `hn-code-master devices revoke` on the master's host can, running or stopped.
- **Secrets.** Provider API keys travel only client to master inside the channel, are written to the master's key store before the profile metadata, are zeroized after use and never appear in events, logs, responses or subscriptions; profile reads show only whether a key is set. Debug output of invite links, codes and keys is redacted.
- **Attribution.** Every change records its actor: the device from the connection, or the master itself for recovery and automatic work.

There is no relay and no cross-master trust yet; each master is its own trust domain.
