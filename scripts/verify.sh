#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd -- "${script_dir}/.." && pwd)"

cd "${repo_root}"
export SQLX_OFFLINE=1

expected_target_dir="${repo_root}/.local/cargo-target"
if [[ -n "${CARGO_TARGET_DIR:-}" && "${CARGO_TARGET_DIR}" != "${expected_target_dir}" ]]; then
	echo "CARGO_TARGET_DIR must be the writable worktree-local target: ${expected_target_dir}" >&2
	exit 1
fi
export CARGO_TARGET_DIR="${expected_target_dir}"

exec "${script_dir}/final-check.sh"
