# Fuzz targets

`cargo-fuzz`/`libfuzzer-sys` targets for hn-code's untrusted-input parsers:
shared provider SSE framing, OpenAI response parsing, OpenRouter stream and
model-catalogue parsing, local OpenAI-compatible `/v1/models` list parsing,
money/price decimal parsing, the postcard wire
codec, stored event records, secure-channel handshake framing and decryption,
key-store record parsing, worktree branch-name validation, and ID parsing.

This directory is nightly-only and is **not** part of the stable workspace build or `./scripts/verify.sh` — the
root `Cargo.toml` excludes it, and `fuzz/Cargo.toml` declares its own empty
`[workspace]` so it never joins the root workspace.

The `fuzz` devshell provides a nightly toolchain pinned by `flake.lock` and
cargo-fuzz, without the default shell's sccache wrapper. From the repo root:

```sh
nix develop .#fuzz --command cargo fuzz build --fuzz-dir fuzz
nix develop .#fuzz --command cargo fuzz run --fuzz-dir fuzz <target_name>
```

Seed inputs live in `seeds/<target_name>/` (tracked; `corpus/` is ignored).
Pass them as an extra corpus directory:

```sh
mkdir -p fuzz/corpus/<target_name>
nix develop .#fuzz --command cargo fuzz run --fuzz-dir fuzz <target_name> \
  fuzz/corpus/<target_name> fuzz/seeds/<target_name>
```

List targets with `nix develop .#fuzz --command cargo fuzz list --fuzz-dir fuzz`.
Each target's goal is simply: never panic on arbitrary bytes, only ever return
`Ok` or a semantic `Err`.

`openai_response_parse` exercises both OpenAI error-body classification and
the private bounded parser for local `/v1/models` responses. Its seeds include
a valid list, absent optional context size, duplicate ids, an invalid context
size, and a malformed envelope.
