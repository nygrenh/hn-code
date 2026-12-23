#!/usr/bin/env bash
# Cross-checks hn-code-master and its process-supervising crates for Windows.
# Run as: nix develop .#windows --command scripts/check_windows.sh
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "${script_dir}/.."
export SQLX_OFFLINE=1

target=x86_64-pc-windows-gnu
if ! command -v "${CC_x86_64_pc_windows_gnu:-x86_64-w64-mingw32-gcc}" >/dev/null; then
	echo "mingw C compiler missing; run inside: nix develop .#windows" >&2
	exit 1
fi

packages=(-p hn-code-master -p hn-code-exec -p hn-code-exec-local -p hn-code-env-nix -p hn-code-folder-git -p hn-code-process-tree-base -p hn-code-script-host -p hn-code-agent-script)

cargo check --locked --target "${target}" "${packages[@]}" --all-targets
cargo clippy --locked --target "${target}" "${packages[@]}" --all-targets --all-features -- -D warnings
