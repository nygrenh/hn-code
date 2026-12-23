#!/usr/bin/env bash
# Read-only verification gate. Independent checks run concurrently, each with
# buffered output; the first failure prints that check's log and kills the rest.
#
# Cargo jobs use separate target subdirectories so they never wait on each
# other's build-directory lock.
set -euo pipefail

export SQLX_OFFLINE=1
script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "${script_dir}/.."

target_base="${CARGO_TARGET_DIR:-$(pwd)/.local/cargo-target}"
log_dir="$(mktemp -d)"
declare -A job_name=() job_start=()
set -m # one process group per job, so a failure can kill the whole tree

cleanup() {
	trap '' INT TERM
	local pid
	for pid in "${!job_name[@]}"; do
		kill -- "-${pid}" 2>/dev/null || true
	done
	wait 2>/dev/null || true
	rm -rf -- "${log_dir}"
}
trap cleanup EXIT
trap 'echo "interrupted" >&2; exit 130' INT TERM

# start <name> <function>: run the function in the background, logging to a file.
start() {
	local name="$1" fn="$2"
	(
		exec >"${log_dir}/${name}.log" 2>&1
		"${fn}"
	) &
	job_name[$!]="${name}"
	job_start[$!]="${SECONDS}"
}

# Wait for every job; on the first failure print its log and exit non-zero.
wait_all() {
	local pid status
	while [[ ${#job_name[@]} -gt 0 ]]; do
		status=0
		wait -n -p pid "${!job_name[@]}" || status=$?
		if [[ -z "${pid:-}" ]]; then
			break
		fi
		local name="${job_name[${pid}]}"
		local secs=$((SECONDS - job_start[${pid}]))
		unset "job_name[${pid}]" "job_start[${pid}]"
		if [[ "${status}" -ne 0 ]]; then
			echo "FAILED: ${name} (${secs}s, exit ${status})" >&2
			cat -- "${log_dir}/${name}.log" >&2
			echo "verification failed: ${name}" >&2
			exit 1
		fi
		echo "ok: ${name} (${secs}s)"
	done
}

job_hk() {
	hk check --all --check --skip-step cargo-clippy
	hk run hn-code-conventions --all --check
}

job_fmt() { cargo fmt --all -- --check; }

job_python_conventions() {
	PYTHONDONTWRITEBYTECODE=1 python3 -m unittest scripts.test_check_conventions
}

# The harness only; no model runs.
job_python_eval() {
	PYTHONDONTWRITEBYTECODE=1 python3 -m unittest scripts.test_eval
}

job_crate_graph() {
	PYTHONDONTWRITEBYTECODE=1 python3 -m unittest scripts.test_check_crate_graph
	PYTHONDONTWRITEBYTECODE=1 python3 scripts/check_crate_graph.py
}

job_diff() { git diff --check; }

job_dependency_policy() { cargo deny --locked check licenses sources; }

# Test runs are timing-sensitive, so they stay serialized in one job; the other
# jobs overlap them.
job_tests() {
	export CARGO_TARGET_DIR="${target_base}"
	cargo nextest run --workspace --all-targets
	cargo nextest run --workspace --all-features --all-targets
	cargo test --workspace --all-features --doc
}

job_check() {
	export CARGO_TARGET_DIR="${target_base}/check"
	cargo check --workspace --all-targets
}

job_clippy() {
	export CARGO_TARGET_DIR="${target_base}/clippy"
	cargo clippy --workspace --all-targets --all-features -- -D warnings
}

# Each schema crate owns its .sqlx/; scripts/sqlx-prepare.sh checks one crate.
job_sqlx() {
	export CARGO_TARGET_DIR="${target_base}/sqlx"
	local sqlx_dirs sqlx_dir crate_dir package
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
}

# Slowest first so the long jobs start immediately.
start tests job_tests
start check job_check
start clippy job_clippy
start sqlx job_sqlx
start hk job_hk
start fmt job_fmt
start python-conventions job_python_conventions
start python-eval job_python_eval
start crate-graph job_crate_graph
start diff job_diff
start dependency-policy job_dependency_policy

wait_all
echo "All verification checks passed in ${SECONDS}s."
