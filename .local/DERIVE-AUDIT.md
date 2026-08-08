# Tau derive architecture audit

## Decision

Do not add a Tau-owned procedural-macro crate or migrate derives in the
current vertical slice. The repeated source is mostly ordinary Rust value
semantics, and the only substantial cross-cutting family is a set of Serde
derives on protocol DTOs. Those DTOs currently have explicit wire behavior
that is more important than shortening their attribute lists.

This is a deliberate deferral, not a rejection of custom derives forever.
The first future candidate is a protocol-specific derive only after it owns
real schema or conversion behavior that cannot be expressed by ordinary
Serde attributes and explicit implementations.

## Audit scope and method

The audit covered all 43 workspace packages reported by `cargo metadata`, the
root workspace manifest, every package manifest, every tracked Rust source
file, the existing crate layout, and the current dependency feature graph.
The source inventory found 53 written `#[derive(...)]` attributes in 15
packages. Counts below are counts in source text; the derives emitted by the
`define_error!` macro are represented by its one macro template rather than
counted once per expansion.

The workspace currently uses Rust 2024, with `serde` 1.0.219, `sqlx` 0.8.6,
`uuid` 1.18.0, `time` 0.3.41, and no direct `syn`, `quote`,
`proc-macro2`, `trybuild`, or custom derive dependency. Cargo resolves newer
patch releases in the existing lockfile, but that does not change the
architecture finding.

## Inventory findings

### Derive counts

| Item                      | Count | Where it occurs                                           |
| ------------------------- | ----: | --------------------------------------------------------- |
| Written derive attributes |    53 | 15 packages; mostly domain/value types                    |
| `Clone`                   |    44 | Domain snapshots, endpoint/config wrappers, protocol DTOs |
| `Debug`                   |    40 | Value types and diagnostics; one private SQLite row       |
| `Eq`                      |    30 | Equality-bearing value types                              |
| `PartialEq`               |    30 | Equality-bearing value types                              |
| `Copy`                    |    10 | Small IDs/status/cursor-like values                       |
| `Default`                 |     3 | `ErrorContext` and two test-only memory stores            |
| `Hash`                    |     1 | `event_log::EventHash`                                    |
| Serde `Serialize`         |    10 | All in `tau-protocol`                                     |
| Serde `Deserialize`       |    13 | All in `tau-protocol`                                     |

The most common exact ordinary list is `Clone, Debug, Eq, PartialEq`, present
11 times. `Clone, Debug` occurs six times and `Clone` six times. These are
different types in different dependency layers, and each trait is directly
justified by the type's use. A Tau derive that only expands one of these lists
would hide a trivial decision without adding behavior or reducing a real
maintenance boundary.

The protocol package has 15 derive attributes in one source file:

- Seven types use the same `Clone, Debug, Eq, PartialEq, Serialize,
Deserialize` list: `WireEvent`, `KnownWireEventPayload`, `Command`,
  `ResumeRequest`, `SyncResponse`, `PairingResponse`, and `Message`.
- `WireTimestamp` and `Cursor` add `Copy`.
- `Frame` derives `Serialize` but intentionally implements `Deserialize`
  manually.
- Four private helper structs derive only `Deserialize`.
- `WireEventPayload` derives value semantics but implements both Serde traits
  manually.

Thus, even the strongest repetition is seven uses of standard Serde plus
standard value traits inside one protocol crate. It is not yet a reusable Tau
behavior across crate boundaries.

### Domain and validation behavior

The domain types do not use Serde derives. Their repeated value derives are
not validation declarations:

- `EventHash` validates its byte length in `from_bytes`, while `LogEvent`
  recomputes a canonical hash over a versioned domain string and event fields
  (`crates/domain/event-log/src/event/mod.rs:9-27,135-196`).
- `EventPayload` maps known and unknown storage kinds explicitly and preserves
  unknown event bodies (`crates/domain/event-log/src/event/mod.rs:29-93`).
- `EventLog` and `SyncState` enforce sequence, previous-hash, lifecycle, and
  cursor invariants in ordinary methods. A derive cannot infer those rules
  from fields.
- `WireTimestamp::to_timestamp` is a fallible boundary conversion that checks
  seconds and nanoseconds (`crates/protocol/protocol/src/lib.rs:32-44`).
  `id-base` exposes `Id` as a UUID alias, not a Tau validation newtype.

There is therefore no actual identifier, time, or domain-validation derive
category in the current code. Adding one would invent a policy before there
are repeated field annotations or a stable validation contract.

### Protocol and wire behavior

Protocol is the one area where repeated external derives are visible, but it
contains behavior that must remain explicit:

- `WireEventPayload` has a custom serializer that emits unknown `data` as raw
  JSON and a custom deserializer that preserves unknown event type and bytes
  (`crates/protocol/protocol/src/lib.rs:61-166`). A blanket generated
  `Deserialize` would lose forward-compatible payload preservation.
- `Frame` uses a private derived `RawFrame` and a manual `Deserialize` impl to
  reject unsupported protocol versions at the boundary
  (`crates/protocol/protocol/src/lib.rs:389-442`). A generated round-trip
  derive must not replace that policy.
- The protocol crate re-exports Serde through the established
  `serde-base` boundary (`crates/protocol/protocol/src/lib.rs:451-455`) and
  uses `#[serde(crate = "serde_base::serde")]` to make derive paths explicit.
  The existing path handling is a useful hygiene boundary, not evidence that
  a generic Tau derive is needed.

The correct future abstraction, if one emerges, would generate a meaningful
wire contract (for example, a versioned conversion or schema declaration),
not merely alias a list of Serde derives. A procedural macro cannot safely
compose with the existing hand-written implementations by pretending that
`WireEventPayload` or `Frame` are ordinary DTOs.

### Error scaffolding

There are 29 production `error_base::define_error!` call sites (30 including
the error-base self-test). The macro generates `ErrorKind` value derives,
the error type's `Debug`, source/context-aware constructors, `Display`,
`Error`, `TauError`, and the short error-construction macro
(`crates/foundation/base/error-base/src/lib.rs:130-357`). This is Tau-owned
behavior, unlike a repeated `#[derive]` list.

It also preserves the repository's error rules: every fallible crate owns its
error category, source chains are retained, locations/backtraces/spans are
carried, and protocol errors remain separate from wire DTOs. Replacing this
with a derive merely to parse enum variants would add a proc-macro build
dependency without improving the current API or diagnostics. It must remain a
declarative macro until field-level error metadata or generated translations
become a demonstrated need.

### Persistence and row mapping

Persistence has no `FromRow` or `sqlx::FromRow` derive. There is one private
`ReplicaEventRow` with `#[derive(Debug)]`; `sqlx::query_as!` supplies the
compile-time checked construction and `row_to_event` explicitly converts it
into domain types (`crates/storage/replica-sqlite/src/rows/mod.rs:6-43` and
`crates/storage/replica-sqlite/src/repository/mod.rs:60-75`). Session SQLite
also performs explicit conversions for IDs, timestamps, hashes, payloads, and
status. This is exactly the intended separation between persistence rows and
domain types. A row derive would blur a boundary the architecture currently
protects.

The repository contains 26 SQLx query macro occurrences and uses the required
compile-time checked forms. No storage/schema derive category is justified.

### Security and application-specific types

Security types reinforce the case for explicit derives. `NoiseKeyPair`
derives `Clone` and `Eq` but implements a deliberate redacting `Debug`
(`crates/security/crypto/src/lib.rs:13-31`), so an automatic Tau debug or
security derive could become a confidentiality bug. `ClientConfig`,
`ServerConfig`, endpoint wrappers, and application result types derive only
the traits their ownership and test semantics require. Test-only `Default`
derives do not represent an application abstraction.

No agent, blob, execution, worktree, relay, or binary-specific derive family
exists. Those crates are currently scaffolds or thin composition layers, so an
application derive would be premature and would violate the lower-layer
dependency direction.

## Category decision

| Category                          | Current evidence                                                 | Decision                                                                       | Owning layer if it later becomes real                        |
| --------------------------------- | ---------------------------------------------------------------- | ------------------------------------------------------------------------------ | ------------------------------------------------------------ |
| Standard value semantics          | 53 attributes, dominated by ordinary traits                      | Keep explicit; no custom derive                                                | The defining crate                                           |
| Serialization/schema              | 15 protocol attributes; custom unknown/version behavior          | Defer; consider one protocol derive only for real schema/conversion generation | `crates/protocol/`                                           |
| Identifier/time/domain validation | Fallible/manual methods, no repeated annotations                 | Do not create                                                                  | Domain or the relevant base type, with explicit APIs         |
| Error scaffolding                 | 29 production `define_error!` calls with source/context behavior | Keep the declarative macro                                                     | `crates/foundation/base/error-base`                          |
| Protocol/wire DTOs                | Stable public boundary, but custom implementations already exist | Keep DTO derives explicit until generated behavior is specified                | `crates/protocol/protocol` plus a future sibling macro crate |
| Persistence/row mapping           | One `Debug` row; SQLx macros and explicit conversions            | Do not create                                                                  | Each SQLite adapter owns rows/migrations                     |
| Application/security derives      | Isolated `Clone`, `Debug`, and test `Default`                    | Do not create                                                                  | The application/security crate                               |

The category split is by dependency and policy family, not by trait name. A
universal `tau-derive` would mix protocol schema, error semantics, storage,
and domain policy and would be difficult to place in the layered tree.

## Recommended crate tree

### Current tree: no new crate

Keep the existing boundaries:

```text
crates/foundation/base/error-base/       # runtime error traits + declarative macro
crates/serialization/base/serde-base/   # Serde dependency and narrow re-exports
crates/protocol/protocol/                # wire DTOs and explicit schema behavior
crates/storage/...                       # adapter-owned rows and migrations
```

Do not put protocol policy in `serde-base`, and do not put a proc-macro crate
under a lower foundation crate merely because it would be shared by many
callers. The lowest shared crate should continue to own only the dependency
neutral API it actually provides.

### First future candidate: one protocol-family proc-macro crate

If a second protocol DTO family or a repeated wire conversion contract makes a
macro worthwhile, add:

```text
crates/protocol/protocol-derive/
  Cargo.toml                  # package tau-protocol-derive, proc-macro = true
  src/lib.rs                   # thin registration/re-export surface
  src/<submodule>/mod.rs       # parser, validation, and expansion modules
```

`tau-protocol-derive` should depend only on host-side macro tooling such as
`syn`, `quote`, and `proc-macro2` unless a concrete design proves another
dependency necessary. It must not depend on `tau-protocol` if
`tau-protocol` is expected to re-export the macro, because that creates a
cycle. If generated code needs runtime traits, put those traits in an
appropriate lower protocol/serialization boundary first, or keep the macro a
direct dependency instead of forcing a re-export.

The protocol runtime crate may eventually expose an opt-in `derive` feature
and re-export the macro, but it should not become a default feature merely to
shorten attributes. The macro must accept an explicit runtime/Serde path or
use a robust crate-name resolution strategy; it must never assume that a
consumer's dependency is literally named `serde_base` or `tau_protocol`.
Generated paths should be absolute and hygiene-safe, and generated impls
must not assume that `crate` refers to Tau's protocol crate.

### Separate error-family crate only if independently justified

If the error DSL later needs field attributes, generated source translations,
or diagnostics that the current declarative macro cannot express, the
coherent second unit would be:

```text
crates/foundation/base/error-derive/
  Cargo.toml                  # package tau-error-derive, proc-macro = true
  src/lib.rs
```

It would be a sibling of `error-base`, not a dependency of protocol or
storage. It should not be added solely because error kinds already contain
standard derives: the existing `define_error!` macro already covers that
repetition. No identifier/time, persistence, application, or catch-all derive
crate is proposed.

## One versus multiple proc-macro crates

The recommendation is **zero now, one initially if triggered, and multiple
only for independently justified dependency families**.

One universal proc-macro crate is the wrong shape. It would either depend on
protocol and error policy, violating the lower-layer direction, or emit
unqualified paths and force every consumer to understand unrelated features.
It would also make every macro change a broader public API and compilation
cost concern.

If the protocol trigger is met, one `tau-protocol-derive` crate is enough:
all current serialization behavior is in `tau-protocol`, and a single macro
crate gives one place for schema diagnostics and UI tests. If the error trigger
is met later, `tau-error-derive` should be separate because its inputs,
generated API, diagnostics, and runtime boundary differ. Splitting individual
macros into separate crates (for example, one each for `Clone`, validation,
and Serde) would multiply proc-macro compilation and versioning overhead
without reflecting a real architectural boundary.

Proc-macro crates are compiled for the host and add parser/code-generation
dependencies such as `syn`, `quote`, and `proc-macro2` to the build graph.
The existing graph already contains multiple upstream procedural-macro
families, including Serde, SQLx, Tokio, Clap, and tracing. That is not a
reason to avoid all macros, but it is a reason to add only a macro that
eliminates meaningful generated behavior. Dependency-family grouping keeps
the incremental and feature cost bounded.

## Future implementation contract

When the trigger is met, the implementation should satisfy all of these
conditions before it is merged:

1. The macro generates Tau-specific behavior (schema metadata, versioned
   conversion, or a validated wire adapter), not just `Clone`, `Debug`, or
   Serde trait tokens.
2. It leaves `WireEventPayload` unknown-payload preservation and `Frame`
   version rejection explicit, or generates equivalent behavior with vectors
   proving byte-for-byte compatibility.
3. It has focused unit tests for parser/expansion helpers and `trybuild` UI
   tests for successful expansion, malformed attributes, unsupported shapes,
   renamed dependencies, and useful field-level diagnostics.
4. It uses `syn::Error` converted to compile errors rather than panicking;
   unsupported input is rejected at the relevant span.
5. It documents which traits and impls are generated. Adding or removing a
   public impl is treated as a semver change, especially for wire types.
6. It uses opt-in feature gating and narrow re-exports. Runtime crates do not
   gain protocol, storage, or application dependencies merely to expose a
   derive.
7. Expansion tests cover `#![no_std]` assumptions only if the target crate
   actually promises them; otherwise the macro must not claim portability it
   does not test.

The first implementation should target a small representative protocol type
and preserve the existing JSON vectors. It should not migrate every ordinary
derive in the workspace in the same change.

## Follow-up triggers

Re-open this decision when at least one of the following is true:

- a second protocol crate or module repeats a non-trivial wire conversion,
  versioning, or schema declaration;
- protocol DTOs acquire repeated field-level metadata that must stay
  consistent across JSON and postcard codecs;
- the error DSL needs structured attributes or generated translations beyond
  `define_error!`;
- a measured build or maintenance problem shows that explicit derives, rather
  than generated behavior, are the bottleneck.

Until then, explicit derives are the clearest public documentation of which
types are cloneable, comparable, serializable, or deserializable, and manual
boundary code remains the safest place for Tau's validation and compatibility
policy.
