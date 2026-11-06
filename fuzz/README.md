# Fuzz targets

`cargo-fuzz`/`libfuzzer-sys` targets for Tau's untrusted-input parsers:
OpenAI SSE/response parsing, the postcard wire codec, stored event records,
secure-channel handshake framing and decryption, key-store record parsing,
worktree branch-name validation, and ID parsing.

This directory is nightly-only (`rust-toolchain.toml` pins `nightly`) and is
**not** part of the stable workspace build or `./scripts/verify.sh` — the
root `Cargo.toml` excludes it, and `fuzz/Cargo.toml` declares its own empty
`[workspace]` so it never joins the root workspace.

cargo-fuzz comes from the Nix devshell, but the devshell's Rust is stable, so
build and run with the host rustup nightly (`cargo +nightly fuzz ...`). Run one target from the repo root:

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
