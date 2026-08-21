# Fuzz targets

`cargo-fuzz`/`libfuzzer-sys` targets for Tau's untrusted-input parsers:
OpenAI SSE/response parsing, the JSON wire codec, secure-channel handshake
framing and decryption, key-store record parsing, worktree branch-name
validation, ID parsing, and the CLI's pending-command record.

This directory is nightly-only (`rust-toolchain.toml` pins `nightly`) and is
**not** part of the stable workspace build or `./scripts/verify.sh` — the
root `Cargo.toml` excludes it, and `fuzz/Cargo.toml` declares its own empty
`[workspace]` so it never joins the root workspace.

Install cargo-fuzz once: `cargo install cargo-fuzz` (already provided by the
Nix devshell). Run one target from the repo root:

```sh
cargo +nightly fuzz run <target_name> --manifest-path fuzz/Cargo.toml
```

or from inside `fuzz/` (the pinned toolchain applies automatically):

```sh
cd fuzz && cargo fuzz run <target_name>
```

List targets with `cargo fuzz list --manifest-path fuzz/Cargo.toml`. Each
target's goal is simply: never panic on arbitrary bytes, only ever return
`Ok` or a semantic `Err`.
