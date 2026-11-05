# Tau

Tau is a Rust application for persistent AI coding sessions. The master owns
session history, model calls, approval decisions, and isolated Git workspaces;
`tau-cli` connects to it over a WebSocket secured by a paired-device channel.

## Development setup

The repository's `flake.nix` provides the Rust toolchain, `hk`, and supporting
format and check tools. With Nix installed and flakes enabled:

```sh
nix develop
nix develop --command cargo build --workspace
```

See [the architecture guide](docs/architecture.md) for crate boundaries and
[coding sessions](docs/coding-sessions.md) for operating the coding workflow.
The canonical read-only verification gate is:

```sh
nix develop --command ./scripts/verify.sh
```

## Run the master

The master listens on `127.0.0.1:4321` by default and uses
`sqlite://tau-session.db` as its shared session database. Configure these with
`TAU_MASTER_ADDRESS` and `TAU_SESSION_DATABASE`. For example:

```sh
TAU_OPENAI_API_KEY=... \
TAU_OPENAI_MODEL=gpt-4.1 \
TAU_SESSION_DATABASE=sqlite://tau-session.db \
nix develop --command cargo run -p tau-master
```

Without `TAU_MODEL_CONFIG`, `TAU_OPENAI_API_KEY` and `TAU_OPENAI_MODEL` supply
the default OpenAI-compatible model profile. A TOML profile registry can be
selected with `TAU_MODEL_CONFIG`; it names model aliases and environment
variables for credentials, so API keys stay outside the file. The master also
supports OpenRouter profiles. See the startup configuration documentation in
`crates/binaries/master/src/main.rs` and model profile handling in the CLI.

The credential store defaults to the native store on macOS and to a private
filesystem store at `.tau/keys` on Linux. Set `TAU_KEY_STORE_BACKEND` to
`native` or `filesystem` to select explicitly, and `TAU_KEY_STORE` to choose a
filesystem path. The master may use `TAU_PAIRING_CODE` for its initial pairing
secret; it is single-use and expires. Before first pairing, obtain the
master's 32-byte public key through a trusted out-of-band channel and set
`TAU_MASTER_STATIC_KEY` on the client. Do not distribute the pairing secret
or static key through the same untrusted channel as the connection.

## Run the CLI

Create a session, note the returned session ID, then use it for subsequent
commands. The master URL defaults to `ws://127.0.0.1:4321`; replica state is
stored separately from the master's durable session database.

```sh
nix develop --command cargo run -p tau-cli -- create-session
nix develop --command cargo run -p tau-cli -- --session-id SESSION_UUID chat
```

For the first client connection, provide the pairing code and pinned master
key (`TAU_PAIRING_CODE` and `TAU_MASTER_STATIC_KEY`). After pairing, the
client's device credential is stored locally. Useful environment settings
include `TAU_MASTER_URL`, `TAU_SESSION_ID`, `TAU_REPLICA_DATABASE`,
`TAU_CREDENTIAL_BACKEND`, `TAU_KEY_STORE`, and `TAU_PENDING_COMMAND`. CLI
options such as `--master-url`, `--session-id`, `--replica-database`,
`--credential-backend`, and `--key-store` can override corresponding values.

The current command surface includes session creation/listing, chat and
message operations, checkpoints, queue inspection/editing, tool approval
decisions, and retained coding workspace review/apply/cleanup. Run
`tau-cli --help` and `tau-cli <command> --help` for the exact options. A
mutating request records a private pending command before it is sent; retry the
same command after an uncertain disconnect to reuse its request ID.

The workspace and approval command spellings are `approval-list`,
`approval-respond <approval-id> <tool-call-id> approve|deny`,
`workspace-status`, `workspace-commit <message>`, `workspace-apply`,
`workspace-output <path>`, and `workspace-cleanup`. Select the session with
`--session-id` or `TAU_SESSION_ID`.

Local command execution is disabled unless `TAU_EXEC_REPOSITORY` is set on the
master. Configure `TAU_EXEC_WORKSPACE` (the workspace name),
`TAU_EXEC_WORKTREE_ROOT`, and `TAU_EXEC_BLOB_ROOT` as well; the configured
repository is the destination checkout. `TAU_EXEC_MAX_CONCURRENT` defaults to 2. The master prepares a retained worktree when a session first needs one.

## Trust and execution

Paired clients belong to one trust domain and may affect shared session state.
Direct execution uses argv; the model's `run_command` tool explicitly invokes
`/bin/sh -c` in the session worktree. Workspace isolation protects the
destination checkout from direct edits during execution, but it is not an OS
security boundary. Pair only clients trusted with the configured workspace and
host permissions.

The project currently targets desktop and server workflows. Mobile clients,
relay deployment, and Postcard protocol support are not implemented.
