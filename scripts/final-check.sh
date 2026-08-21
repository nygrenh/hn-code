#!/usr/bin/env bash
set -euo pipefail

export SQLX_OFFLINE=1

echo "Running read-only hk checks..."
hk check --all --check

echo "Checking Rust formatting..."
cargo fmt --all -- --check

echo "Checking the workspace..."
cargo check --workspace --all-targets

echo "Running default-feature tests..."
cargo nextest run --workspace --all-targets

echo "Running all-feature tests..."
cargo nextest run --workspace --all-features --all-targets

echo "Running all-feature doctests..."
cargo test --workspace --all-features --doc

echo "Running strict all-feature Clippy..."
cargo clippy --workspace --all-targets --all-features -- -D warnings

echo "Running Tau convention checks and tests..."
hk run tau-conventions --all --check

PYTHONDONTWRITEBYTECODE=1 python3 -m unittest scripts.test_check_conventions

echo "Checking the diff..."
git diff --check

echo "All verification checks passed."
