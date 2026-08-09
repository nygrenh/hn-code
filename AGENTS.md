# Tau development conventions

## Workspace layout

- Crate directories use concise kebab-case names: `crates/<category>/<crate>`.
- Internal Cargo package names use the `tau-` namespace, for example `tau-event-log`.
- Keep dependency direction aligned with the crate plan. Lower layers must not depend on domain, application, transport, or executable crates.
- Keep protocol DTOs, domain types, and persistence row types separate. Convert explicitly at boundaries.

## Project workflow

- Delegate implementation and fix tasks to subagents in isolated git worktrees whenever practical. The main agent integrates the changes and runs final verification.
- Temporary audits, design proposals, subagent reports, and similar working documents belong under `.local/`; `.local/` is gitignored and must not be committed. Keep documents in the repository root only when they are intentional, permanent project documentation.
- Never bypass repository hooks with `HK=0`, `--no-verify`, or an equivalent override. If `hk` is unavailable on `PATH`, run Git operations that invoke hooks inside the Nix environment, for example `nix develop --command git commit -m "message"`; treat hook findings as failures to fix and rerun the command.

## Modules and files

- Prefer `src/<submodule-name>/mod.rs` for submodules. `mod.rs` may contain the implementation.
- `lib.rs` and `main.rs` should primarily declare modules, compose the crate, and re-export its public API.
- Split files when they mix independent responsibilities or grow beyond roughly 200 lines.
- Put SQL schemas in numbered migration files, not Rust string constants.
- Move tests from large implementation files to `src/tests/mod.rs`; use integration tests when testing the public API.
- Keep implementation modules private or pub(crate) unless their module path is a supported API. Public module paths and root re-exports are compatibility commitments.
- Crate roots declare `pub mod prelude;` and `pub mod re_exports;` when those support modules are public; keep their bodies in `src/prelude.rs` and `src/re_exports.rs`, never inline in `lib.rs` or `main.rs`.
- Every Rust source file under a crate's `src` tree begins with `use crate::prelude::*;` after inner attributes and inner documentation. The crate roots and the `prelude.rs`/`re_exports.rs` support files are exceptions. The Tau convention checker autofixes this layout and must remain enabled in hk.

## API design

- Tau APIs use Rust vocabulary for casing, getters, iterators, constructors,
  and as_/to_/into_; single-value conversions use
  From/TryFrom/AsRef/AsMut, not direct Into/TryInto impls.
- Tau uses distinct newtypes for semantically distinct identifiers, hashes,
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

## Errors

- Do not add `anyhow` or `thiserror`.
- Every fallible crate owns its `Error` and `ErrorKind`.
- Define one crate-local error-construction macro per fallible crate using `error-base`.
- Construct Tau errors through that macro, not direct `Error::new` calls.
- Use short error-kind syntax:

  ```rust
  session_err!(InvalidLifecycle, "session is already complete");
  session_err!(InvalidEvent { field: "sequence" }, "invalid event", source);
  ```

- Error construction must preserve source chains and diagnostic context across translations.
- Error categories are semantic and machine-readable; messages are human-readable.
- Protocol error responses are separate stable wire DTOs.
- Display contains the concise safe human message. ErrorKind or a dedicated
  wire code carries machine-readable classification; internal debug
  representations never become protocol error text. Messages are lowercase,
  have no trailing punctuation, and exclude secrets.
- Externally reachable malformed-input and operational paths return semantic
  errors rather than expect, unreachable!, or equivalent invariant panics. A
  retained panic documents its caller precondition or private impossible
  invariant.
- Every public fallible API documents error categories, side effects,
  post-error state, and applicable panic/blocking/cancellation behavior with
  Errors and Panics rustdoc sections.

## Dependencies and APIs

- Put shared external dependencies in the lowest logical base crate.
- Keep base preludes and re-exports narrow and intentional; do not glob-import upstream preludes into public APIs.
- Ordinary Tau APIs do not expose whole upstream crates, SQLx pools,
  persistence rows, migration helpers, or implementation facades. An
  unavoidable upstream type has an explicit supported compatibility surface.
- Protocol DTOs own wire representation and codec-facing Serde. Domain and
  persistence types remain separate and do not gain Serde for convenience;
  an optional serde feature requires an explicit boundary decision.
- Public dependencies, aliases, trait bounds, and conversion implementations
  do not leak replaceable implementation dependencies from a stable-facing
  Tau API.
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
- Transport is raw I/O; it must not own protocol, synchronization, crypto policy, or persistence.
- Sync is runtime- and transport-neutral.
- SQLite adapters own their schemas and migrations. One session database represents one session; global indexes belong to global storage.

## Async and resource lifecycle

- Every long-lived server or task owner has explicit cancellation,
  supervision, bounded resources, and join/drain semantics. Detached tasks do
  not hide failures or cleanup that affect the owner.
- Every async API documents deadlines/timeouts, cancellation points,
  atomicity or partial-commit behavior, post-cancellation state, ordering,
  and cleanup guarantees.
- Synchronous filesystem, process, CPU-heavy, and other potentially blocking
  work is isolated from async executor workers. Runtime coupling is
  intentional and effective dependency features remain minimal.
- Raw transports enforce message/resource limits and define peer-close,
  timeout, send/receive failure, retry, and terminal-state behavior. Higher
  layers retain protocol, synchronization, persistence, and crypto policy.

## Verification

- Keep Rust formatting and Clippy policy stable-only: `rustfmt.toml`,
  `clippy.toml`, and the workspace lints are authoritative. Do not add
  nightly-only rustfmt settings or broad Clippy groups without a bounded,
  documented policy decision.
- Resource-backed tests use isolated deterministic fixtures with cleanup
  guards. Network/integration tests use bounded timeouts and no external
  services.
- Public boundary, error, protocol, storage, and security changes include
  negative-path regression tests. Security state machines cover malformed
  input, wrong keys, replay/order, expiry, authorization, cancellation, and
  cleanup.
- Public cross-task contracts have compile-time auto-trait/object-use tests.
  Parser, codec, key-store, and event/state changes add property/fuzz evidence
  when an adopted tool and corpus exist.
- SQLx checks/tests run with SQLX_OFFLINE=1; dependency feature changes are
  reviewed with cargo tree -e features and cargo tree --duplicates.
- Before any package changes from publish = false, provide package metadata,
  README/documentation links, permissive license files and dependency review,
  release notes with breaking-change labels, a deprecation/migration path,
  and public-dependency stability review.

Before committing Rust changes, run:

```text
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo test --workspace --all-targets
git diff --check
```

For dependency changes, also inspect `cargo tree -e features` and `cargo tree --duplicates`.

When a task is complete, run the full workflow manually:

```text
nix develop --command ./scripts/final-check.sh
```

The workflow runs hk's fix-capable actions first, then all configured checks and the Tau convention checks. Findings that remain after the fix phase must be corrected manually and the workflow rerun.

If a commit hook reports `hk: command not found` outside the Nix environment, rerun the operation through `nix develop --command ...`; do not disable the hook. The same Nix-environment rule applies to commit amendments and other hook-triggering Git operations.
