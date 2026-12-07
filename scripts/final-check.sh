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

echo "Running hn-code convention checks and tests..."
hk run hn-code-conventions --all --check

PYTHONDONTWRITEBYTECODE=1 python3 -m unittest scripts.test_check_conventions

echo "Checking crate graph conformance..."
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest scripts.test_check_crate_graph
PYTHONDONTWRITEBYTECODE=1 python3 scripts/check_crate_graph.py

echo "Checking per-crate SQLx metadata..."
# Each schema crate owns its .sqlx/; scripts/sqlx-prepare.sh checks one crate.
mapfile -t sqlx_dirs < <(find crates -mindepth 3 -maxdepth 4 -type d -name .sqlx | sort)
if [[ ${#sqlx_dirs[@]} -eq 0 ]]; then
	echo "No crate has .sqlx/ metadata; skipping."
fi
for sqlx_dir in "${sqlx_dirs[@]}"; do
	crate_dir="$(dirname -- "${sqlx_dir}")"
	package="$(sed -n 's/^name = "\(.*\)"$/\1/p' "${crate_dir}/Cargo.toml" | head -n 1)"
	if [[ ! -x scripts/sqlx-prepare.sh ]]; then
		echo "${crate_dir} has .sqlx/ but scripts/sqlx-prepare.sh is missing" >&2
		exit 1
	fi
	echo "Checking SQLx metadata for ${package}..."
	scripts/sqlx-prepare.sh --check -p "${package}"
done

echo "Checking the diff..."
git diff --check

echo "All verification checks passed."
