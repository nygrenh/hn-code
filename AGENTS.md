# Tau development conventions

## Workspace layout

- Crate directories use concise kebab-case names: `crates/<category>/<crate>`.
- Internal Cargo package names use the `tau-` namespace, for example `tau-event-log`.
- Keep dependency direction aligned with the crate plan. Lower layers must not depend on domain, application, transport, or executable crates.
- Keep protocol DTOs, domain types, and persistence row types separate. Convert explicitly at boundaries.

## Project workflow

- Delegate implementation and fix tasks to subagents in isolated git worktrees whenever practical. The main agent integrates the changes and runs final verification.
- Temporary audits, design proposals, subagent reports, and similar working documents belong under `.local/`; `.local/` is gitignored and must not be committed. Keep documents in the repository root only when they are intentional, permanent project documentation.

## Modules and files

- Prefer `src/<submodule-name>/mod.rs` for submodules. `mod.rs` may contain the implementation.
- `lib.rs` and `main.rs` should primarily declare modules, compose the crate, and re-export its public API.
- Split files when they mix independent responsibilities or grow beyond roughly 200 lines.
- Put SQL schemas in numbered migration files, not Rust string constants.
- Move tests from large implementation files to `src/tests/mod.rs`; use integration tests when testing the public API.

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

## Dependencies and APIs

- Put shared external dependencies in the lowest logical base crate.
- Keep base preludes and re-exports narrow and intentional; do not glob-import upstream preludes into public APIs.
- Do not enable broad dependency features such as Tokio `full`.
- Keep SQLx migration features only when the migration API is actually used.
- All SQLx database access must use compile-time checked macros (`query!`,
  `query_as!`, `query_scalar!`, and their file variants); runtime query
  functions are not permitted. SQLx builds and checks require `SQLX_OFFLINE=1`
  and checked query metadata must be kept up to date.
- Transport is raw I/O; it must not own protocol, synchronization, crypto policy, or persistence.
- Sync is runtime- and transport-neutral.
- SQLite adapters own their schemas and migrations. One session database represents one session; global indexes belong to global storage.

## Verification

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
