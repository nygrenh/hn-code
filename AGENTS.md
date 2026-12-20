# hn-code development conventions

## Workspace layout

- Crate directories use concise kebab-case names: `crates/<category>/<crate>`.
- Internal Cargo package names use the `hn-code-` namespace, for example `hn-code-event-log`.
- Keep dependency direction aligned with the crate plan. Lower layers must not depend on domain, application, transport, or executable crates.
- Keep protocol DTOs, domain types, and persistence row types separate. Convert explicitly at boundaries.
- Crate graph rules, enforced by `scripts/check_crate_graph.*` in `scripts/verify.sh`:
  - `crates/protocol/protocol` has no domain or application dependencies.
  - `hn-code-event-records` is the only protocol-category crate that domain crates may use.
  - Wire-to-domain conversion lives only in `hn-code-master-endpoint` and `hn-code-client-state`.
  - Application crates never depend on concrete adapters.
  - Core crates never depend on `crates/client/*`; client crates never depend on `crates/application/*`, `hn-code-session-sqlite`, or `hn-code-master-sqlite`.

## Compatibility

- Until 1.0 there is no backwards compatibility of any kind: no data migration from older schemas, no older wire versions, no aliases, deprecation paths, or shims. Compatibility code is a finding.

## Code comments

- Keep comments short and to the point: one line, max two. No filler.
- Explain what the code does and why, not what it used to do.
- Reread each comment before writing it and cut anything a reader doesn't strictly need.

## Git commits

- Never add a `Co-Authored-By` trailer or a "Generated with Claude Code" line to commit messages.
- Keep commit messages short and to the point, same as code comments. A single sentence in the body is usually enough; go longer only if the change genuinely needs it.

## Project workflow

- Delegate implementation and fix tasks to subagents in isolated git worktrees
  whenever practical. The main agent owns scope decisions, integrates selected
  changes, and runs final verification.
- Give each delegated task a concrete objective, dependency order, and disjoint
  file scope. A subagent must not edit another batch's files; report the exact
  worktree, revision, files changed, tests run, and unresolved risks.
- Keep the main worktree available for integration and review. Do not ask a
  subagent to work directly in a shared worktree when an isolated worktree is
  practical. Do not create overlapping worktrees for the same file scope.
- Temporary audits, design proposals, subagent reports, and similar working documents belong under `.local/`; `.local/` is gitignored and must not be committed. Keep documents in the repository root only when they are intentional, permanent project documentation.
- For audits and policy reviews, do not modify tracked files or commit unless
  the user explicitly requests that change. Keep the evidence, decision ledger,
  and proposed policy under `.local/`.
- Never bypass repository hooks with `HK=0`, `--no-verify`, or an equivalent
  override. A generated hook command containing an internal `HK` conditional is
  not permission to set `HK=0`; developers must never set it. If `hk` is
  unavailable on `PATH`, run the hook-triggering Git operation inside the Nix
  environment, for example
  `nix develop --command git commit -m "message"`; treat hook findings as
  failures to fix and rerun.
- Use `flake.nix` as the source of the repository toolchain and verification
  environment. Run Cargo, hk, Python tooling, and repository scripts through
  `nix develop --command ...` when the command depends on repository tools.
  SQLx commands must run with `SQLX_OFFLINE=1`; the Nix shell exports it, and a
  command that overrides the environment must set it explicitly.

## Performance and ripgrep-derived scope

- The ripgrep practices are engineering guidance, not a mandate to add a
  search engine, matcher hierarchy, SIMD, unsafe code, or a benchmark suite to
  hn-code. Use the practice that matches hn-code's event/protocol workload and record
  non-applicable practices as accepted exceptions.
- The GUI has a responsiveness requirement: per-rebuild and per-frame work is bounded by what is
  on screen, never by history, and all unbounded or blocking work runs off the UI thread.
  `hn-code-gui` keeps a stress fixture (`demo::stress`) and deterministic work-counter tests
  (rebuilds, markdown parses, rows built, runs shaped, redraws) that gate CI. Wall-clock
  budgets are recorded in the GUI performance plan, measured on the owner's reference machine
  with the headless report, and enforced in CI only as a coarse complexity ceiling. The GUI
  logs slow phases and UI-thread stalls at runtime; a stall or automatic degradation is shown
  to the user. Other crates keep the deferred benchmark policy below.
- Outside the GUI, the current project scope has no benchmark harness, benchmark CI job,
  latency budget, allocation budget, allocator change, SIMD/unsafe fast path,
  or broad “crazy optimization” effort. Do not optimize event-log clones,
  replica copies, secure-channel buffers, or history loading merely because a
  scan found allocations or whole-history work.
- Resource limits, bounded waits, cancellation, error propagation, protocol
  correctness, and negative-path tests are mandatory correctness/lifecycle
  work and are not deferred as performance work.
- Before a future change makes a performance claim or changes a hot path, the
  proposal records the workload/corpus, correctness-equivalent baseline,
  measured result, acceptance threshold, and resource/complexity constraints.
  Then add the smallest focused benchmark or profiling evidence appropriate to
  the claim. A specialized path must have an explicit applicability predicate,
  a trustworthy general fallback, and shared semantic/differential tests.
- Whole-chain verification on actor open and subscription replay are accepted
  baselines. Bounds and backpressure are correctness work, not performance work.
- Absence of a benchmark is not evidence that an implementation is optimal. It
  is an explicit deferred decision until a performance requirement or claim
  reopens the measurement gate.

## Modules and files

- Prefer `src/<submodule-name>/mod.rs` for submodules. `mod.rs` may contain the implementation.
- `lib.rs` and `main.rs` should primarily declare modules, compose the crate, and re-export its public API.
- Split files when they mix independent responsibilities or grow beyond roughly 200 lines.
- Put SQL schemas in numbered migration files, not Rust string constants.
- Move tests from large implementation files to `src/tests/mod.rs`; use integration tests when testing the public API.
- Keep implementation modules private or pub(crate) unless their module path is a supported API. Public module paths and root re-exports are compatibility commitments.
- Crate roots declare `pub mod prelude;` and `pub mod re_exports;` when those support modules are public; keep their bodies in `src/prelude.rs` and `src/re_exports.rs`, never inline in `lib.rs` or `main.rs`.
- Every Rust source file under a crate's `src` tree begins with `use crate::prelude::*;` after inner attributes and inner documentation. The crate roots and the `prelude.rs`/`re_exports.rs` support files are exceptions. The hn-code convention checker autofixes this layout and must remain enabled in hk.
- A module split is justified by an independent responsibility or compatibility
  boundary, not by line count alone. Preserve supported root re-exports while
  moving implementation behind private modules.
- Tests for private implementation details may live in `src/tests/mod.rs` when
  the implementation file is large. Tests of a supported public API belong in
  downstream integration tests where an in-crate test could hide a compatibility
  break. Move tests as part of the owning implementation batch; do not run a
  broad test-placement refactor concurrently with a lifecycle/security fix.

## API design

- hn-code APIs use Rust vocabulary for casing, getters, iterators, constructors,
  and as_/to_/into_; single-value conversions use
  From/TryFrom/AsRef/AsMut, not direct Into/TryInto impls.
- hn-code uses distinct newtypes for semantically distinct identifiers, hashes,
  units, and validated values. A mode/choice uses an enum, struct, tuple, or
  newtype instead of an ambiguous positional bool/Option.
- Invariant-bearing fields stay private. Public fields are limited to
  intentionally passive wire DTOs or C-like records with an explicit
  compatibility decision.
- Generic bounds express only implementation requirements; data structures do
  not carry derivable bounds. Every public trait has an explicit open,
  object-use, or sealed design decision.
- Public value types implement applicable common traits, especially Debug.
  Custom Debug is non-empty and redacts secrets. Intended Send/Sync contracts
  have compile-time assertions.
- Workspace-internal generated macros are #[doc(hidden)] with a documented
  contract. A user-facing item macro accepts Rust-like syntax, visibility and
  attributes where applicable, and tests its scopes and type paths.
- A public resource handle has a useful, non-empty `Debug` implementation;
  custom output redacts secrets, pairing codes, key material, and transport
  internals. Add `From`/`TryFrom`/`AsRef` for genuine single-value
  conversions.
- Public semantic identifiers, hashes, timestamps, units, and validated values
  have one owner. A protocol representation is a separate wire type with one
  explicit conversion; do not publish a raw digest alias for a domain identity.
- Exception: identifier newtypes in `hn-code-id-base` derive Serde transparently
  and are used directly in wire DTOs and event records. No other domain type
  gains Serde.

## Errors

- Do not add `anyhow` or `thiserror`.
- Every fallible crate owns its `Error` and `ErrorKind`.
- Define one crate-local error-construction macro per fallible crate using `error-base`.
- Construct hn-code errors through that macro, not direct `Error::new` calls.
- Use short error-kind syntax:

  ```rust
  session_err!(InvalidLifecycle, "session is already complete");
  session_err!(InvalidEvent { field: "sequence" }, "invalid event", source);
  ```

- Error construction must preserve source chains and diagnostic context across translations.
- Error categories are semantic and machine-readable; messages are human-readable.
- Protocol error responses are separate stable wire DTOs.
- Wire error codes are produced by exactly one mapping function in
  `hn-code-master-endpoint`. Durable outcomes are never RPC errors; there is no
  `Unknown` outcome.
- Display contains the concise safe human message. ErrorKind or a dedicated
  wire code carries machine-readable classification; internal debug
  representations never become protocol error text. Messages are lowercase,
  have no trailing punctuation, and exclude secrets.
- Externally reachable malformed-input, operational, entropy, filesystem,
  lock-poisoning, timeout, cancellation, and peer-fault paths return semantic
  errors rather than `unwrap`, `expect`, `panic!`, `unreachable!`, or an
  equivalent invariant panic.
- The requested `unwrap`/`expect` exception is category-based. Test assertions
  and test-fixture setup may use `unwrap`, `expect`, and `panic!` when the
  failure is the fixture invariant being asserted. That exception never covers
  missing deadlines, detached tasks, ignored cleanup, or untested failure
  propagation.
- Production `unwrap`/`expect` is permitted only for a private programmer
  invariant with a documented caller precondition, a validated input/type
  invariant, and no operational source of failure such as external input,
  filesystem or network I/O, randomness/entropy, lock poisoning, timeout, or
  cancellation. This includes only justified static or validated
  initialization. A public fallible constructor and `Default` implementation
  must not hide operational fallibility behind `expect`; make known constants
  structurally infallible instead.
- Every retained production `unwrap`/`expect` has a nearby reason or rustdoc
  precondition and is listed in the current audit exception ledger. If the
  constructor later gains operational setup, replace the expectation with
  semantic error propagation.
- Non-panicking fallback combinators such as `unwrap_or` and
  `unwrap_or_else` are not panic exceptions, but their defaults still require
  an explicit semantic review.
- A retained panic documents its private impossible invariant and caller
  precondition; it is never an error-reporting mechanism for malformed or
  operational input.
- Every public fallible API documents error categories, side effects,
  post-error state, and applicable panic/blocking/cancellation behavior with
  Errors and Panics rustdoc sections.

For public async APIs, the same rustdoc must state deadlines or caller-owned
deadline policy, cancellation points, atomicity or partial commit, ordering,
blocking behavior, post-cancellation state, and cleanup guarantees.

## Dependencies and APIs

- Put shared external dependencies in the lowest logical base crate.
- Keep base preludes and re-exports narrow and intentional; do not glob-import upstream preludes into public APIs.
- Ordinary hn-code APIs do not expose whole upstream crates, SQLx pools,
  persistence rows, migration helpers, or implementation facades. An
  unavoidable upstream type has an explicit supported compatibility surface.
- Protocol DTOs own wire representation and codec-facing Serde. Domain and
  persistence types remain separate and do not gain Serde for convenience;
  an optional serde feature requires an explicit boundary decision.
- Public dependencies, aliases, trait bounds, and conversion implementations
  do not leak replaceable implementation dependencies from a stable-facing
  hn-code API.
- SQLite adapters configure migrations and required connection-local pragmas
  on every supported construction path. Injected pools are rejected, wrapped,
  or validated before use; raw pools are internal or test-only.
- Storage validates row/domain values on read and write, adds SQL constraints
  for expressible persistent invariants, and distinguishes semantic conflicts
  from operational database failures while preserving sources.
- Do not enable broad dependency features such as Tokio `full`.
- Keep SQLx migration features only when the migration API is actually used.
- All SQLx database access must use compile-time checked macros (`query!`,
  `query_as!`, `query_scalar!`, and their file variants); runtime query
  functions are not permitted. SQLx builds and checks require `SQLX_OFFLINE=1`
  and checked query metadata must be kept up to date.
- Whole upstream crates are never re-exported from ordinary hn-code APIs. Keep
  `serde`, `serde_json`, `clap`, `tracing-subscriber`, and equivalent
  implementation crates private, or isolate a deliberately unstable adapter
  whose upstream compatibility contract is explicit.
- A selected upstream type in a public signature (`Uuid`, `OffsetDateTime`,
  `Bytes`, hash types, Snow state, or similar) is either an explicitly
  supported compatibility surface or is wrapped in a hn-code-owned boundary type.
  Do not replace such a type silently.
- Direct Serde DTO conversion is a format/diagnostic adapter, not an untrusted
  frame boundary. `JsonCodec` or the owning validated codec remains
  responsible for size, version, and semantic validation. Any public direct-
  Serde surface states that trust precondition explicitly.
- Before a dependency or feature change, run from the Nix environment:
  `nix develop --command cargo tree -e features --workspace` and
  `nix develop --command cargo tree --workspace --duplicates`. Do not enable
  broad dependency features such as Tokio `full` without a bounded policy
  decision.
- Transport is raw I/O; it must not own protocol, synchronization, crypto policy, or persistence.
- `hn-code-client-state` is sans-I/O: no tokio, transport, crypto, or key-store dependency.
- SQLite adapters own their schemas and migrations. One session database represents one session; global indexes belong to the master database.
- Each schema crate has its own `.sqlx/`, generated by `scripts/sqlx-prepare.sh` and checked per crate by `scripts/verify.sh`. Migrations start at 0001 per crate.
- Every SQLite open goes through `hn-code-storage-base::open_sqlite`.

## Event and wire format

- Event and wire bodies are frozen per kind from 1.0. Until then a body change is deliberate: update its encoded-body snapshot (`HN_CODE_UPDATE_SNAPSHOTS=1` with the snapshot tests in `hn-code-event-records` and `hn-code-protocol`) and wipe stored session databases. Kind registries are append-only `u16` values; codes are open; evolution happens through `ext` tails. Forbidden serde attributes are rejected by the lint test.
- `MAX_EVENT_BYTES` is 32 KiB and every event fits the 64 KiB frame; larger content is stored as blobs.

## Documentation

- Docs never cite source line numbers or duplicate constant values; name symbols instead.

## Async and resource lifecycle

- Every long-lived server or task owner has explicit cancellation,
  supervision, bounded resources, and join/drain semantics. Detached tasks do
  not hide failures or cleanup that affect the owner.
- Every async API documents deadlines/timeouts, cancellation points,
  atomicity or partial-commit behavior, post-cancellation state, ordering,
  and cleanup guarantees.
- One supervised actor per session is the single writer of its database.
  Library crates have no process-global mutable statics (enforced by the
  hn-code-conventions check). Test fault injection goes only through test-only
  constructors.
- Synchronous filesystem, process, CPU-heavy, and other potentially blocking
  work is isolated from async executor workers. Runtime coupling is
  intentional and effective dependency features remain minimal.
- Raw transports enforce message/resource limits and define peer-close,
  timeout, send/receive failure, retry, and terminal-state behavior. Higher
  layers retain protocol, synchronization, persistence, and crypto policy.
- The GUI watchdog thread follows the same owner/stop/join rules; it never touches UI state.

## Platforms

- `hn-code-master` supports Unix and Windows. Platform-specific code lives behind
  small per-platform modules. `unsafe` is allowed only in
  `hn-code-process-tree-base`'s Windows job module, each block with a `SAFETY`
  comment.

## Verification

- Keep Rust formatting and Clippy policy stable-only: `rustfmt.toml`,
  `clippy.toml`, and the workspace lints are authoritative. Do not add
  nightly-only rustfmt settings or broad Clippy groups without a bounded,
  documented policy decision. The strict CI baseline is
  `cargo clippy --workspace --all-targets --all-features -- -D warnings`;
  document any intentional difference rather than relying on hk defaults.
- Resource-backed tests use isolated deterministic fixtures with cleanup
  guards. Network/integration tests use loopback or another local fixture,
  bounded accept/read/write/join deadlines, explicit task abort/drain on
  failure, and no external services. Test-only `unwrap` does not replace
  those requirements.
- Public boundary, error, protocol, storage, security, and lifecycle changes
  include negative-path regression tests. Security state machines cover
  malformed input, wrong keys, first-pair authorization, replay/order, expiry,
  throttling/lockout, cancellation, partial commit, and cleanup.
- Public cross-task contracts have compile-time auto-trait/object-use tests.
  Parser, codec, key-store, and event/state changes add property/fuzz evidence;
  fuzz targets live in the standalone `fuzz/` workspace. Where no target fits,
  the current audit records an explicit defer rather than claiming that evidence.
- SQLx checks/tests run with `SQLX_OFFLINE=1`; checked query metadata must be
  current. Dependency feature changes are reviewed with both cargo-tree
  commands above.
- Before any package changes from publish = false, provide package metadata,
  README/documentation links, permissive license files and dependency review,
  release notes with breaking-change labels, and public-dependency
  stability review.

### Nix and canonical commands

`flake.nix` is the source of the repository's toolchain and installed tooling.
Use the Nix environment for Cargo, hk, Python, convention, and repository
script commands:

```text
nix develop --command cargo fmt --all -- --check
nix develop --command cargo check --workspace --all-targets
nix develop --command cargo nextest run --workspace --all-targets
nix develop --command cargo nextest run --workspace --all-features --all-targets
nix develop --command cargo test --workspace --doc --all-features
nix develop --command cargo clippy --workspace --all-targets --all-features -- -D warnings
nix develop --command hk run hn-code-conventions --all --check
nix develop --command env PYTHONDONTWRITEBYTECODE=1 python3 scripts/test_check_conventions.py
nix develop --command scripts/check_crate_graph.*
nix develop --command scripts/sqlx-prepare.sh -p <schema-crate> --check   # per crate with .sqlx/
git diff --check
```

The repository must provide one read-only aggregate command:

```text
nix develop --command ./scripts/verify.sh
```

`scripts/verify.sh` runs the commands above, including the crate-graph
conformance script and the per-crate sqlx checks, keeps `SQLX_OFFLINE=1`, fails on
the first finding, and does not edit tracked files. Independent checks run
concurrently with buffered output (Cargo jobs use separate target
subdirectories; test runs stay serialized because they are timing-sensitive),
and the first failing check's log is printed. The verify gate deviates from `hk check` by skipping hk's
`cargo-clippy` step, a duplicate of the strict all-features Clippy job.
`nix flake check
--print-build-logs` is an additional Nix/hk check; it does not replace the
explicit Cargo gates unless its steps are shown to be equivalent.

`scripts/final-check.sh` remains a compatibility entry point for existing
callers and runs the same read-only gate. The `verify.sh` wrapper establishes
the repository root before invoking it, so the canonical command is stable
when called from another directory. Fix-capable actions remain in the normal
hk pre-commit/fix paths and must be kept separate from read-only audits.

Two checks need their own Nix shells and are not part of `verify.sh`:

```text
nix develop .#windows --command scripts/check_windows.sh   # Windows cross check
nix develop .#fuzz --command cargo fuzz build --fuzz-dir fuzz
```

Run the Windows check when touching platform code: process execution,
filesystem permissions, the admin channel, or signals.

### Local dev session (`scripts/hn-code-dev-zellij.sh`)

- The script starts a Zellij session with a master pane and a client pane,
  each auto-rebuilding via `watchexec` on source changes. State lives in
  `.hn-code/`; the client pane pairs through `hn-code-master invite | hn-code masters add`
  and creates a project, profile and session on first run.
- `HN_CODE_DATA_DIR` is the master data directory; `HN_CODE_CONFIG_DIR` is the CLI's.
  Logs live under `$HN_CODE_DATA_DIR/logs`.
- Processes call `process_base::init_tracing`, which writes structured
  logs to stderr and, when `HN_CODE_LOG_FILE` is set, also appends them to a file.
  Read those files (e.g. `tail -f` on the log under the data dir) instead of
  a Zellij pane's screen: `zellij action dump-screen` needs an attached
  interactive client and does not work from a non-TTY shell, and scrollback
  is lossy under high-volume `HN_CODE_LOG=debug` output.
- The inline TUI renders into the terminal, so its pane cannot be read by
  an agent; use logs.
- `HN_CODE_LOG` (an `EnvFilter` expression, e.g. `debug` or `hn_code_master=debug`)
  controls verbosity.

### Hooks

- Repository hooks remain enabled and may run the fast flake pre-commit
  fix/check steps, but hook success is not a substitute for the canonical
  read-only verification command.
- Never set `HK=0`, pass `--no-verify`, or use an equivalent hook bypass. A
  generated hook containing an internal `HK` conditional is not an accepted
  developer workflow and must not be used to suppress findings.
- If a hook reports `hk: command not found` outside the Nix environment, rerun
  the hook-triggering Git operation through `nix develop --command ...`; do not
  disable the hook. Hook findings are failures to fix and rerun.

### Audits and checklist maintenance

- Every audit records the current revision, uses `rg` for inventory/evidence,
  and maps each practice/finding to exactly one of: fix now,
  planned/deferred, accepted exception, or design gate.
- Do not silently waive a finding. An accepted exception records the evidence,
  rationale, owner, assumptions, test/verification evidence, and a revisit
  trigger. A deferred item records why it is out of the current scope and what
  event reopens it.
- When reports disagree, validate the important claim against current HEAD and
  record the contradiction and resolution in the decision package. Retain the
  original report ID or record its explicit superseding ID.
- Keep the requirement matrix, fix queue, exception ledger, and verification
  checklist under `.local/ripgrep-practices-audit/`; update them when code,
  commands, features, hooks, or policy changes. `.local/` artifacts are not
  committed unless a user explicitly promotes one to permanent documentation.
- A policy change that alters a public API, wire contract, error contract,
  resource bound, or security gate includes the relevant negative-path tests
  and updates the checklist before being called complete.

### Subagents and worktrees

- Implementation/fix tasks are delegated to isolated worktrees whenever
  practical. Each task receives a dependency-ordered objective and a disjoint
  file scope; the main agent integrates rather than having multiple agents edit
  the same path.
- A subagent reports its worktree, base revision, changed paths, tests/checks,
  compatibility or security assumptions, and remaining findings. A report or
  proposal alone does not mark a goal complete.
- The main agent reruns the final Nix-backed read-only gate after integration.
  Do not commit, amend, push, or open external coordination from an audit task
  unless the user explicitly asks for that action.
