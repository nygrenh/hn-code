#!/usr/bin/env bash
# Builds hn-code at a committed revision for scripts/eval/run.py.
# Usage, inside `nix develop .#eval`: scripts/eval/build_arm.sh <revision|baseline> <new directory>
set -euo pipefail

# The last revision that offers the model its tools directly, without run_script.
baseline=0311a64afd6f07b0a3bd841be1d4248ce6810394

if [[ $# -ne 2 ]]; then
	echo "usage: ${0##*/} <revision|baseline> <new directory>" >&2
	exit 2
fi
repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
name="$1"
[[ "${name}" == baseline ]] && name="${baseline}"
revision="$(git -C "${repo_root}" rev-parse --verify "${name}^{commit}")"
mkdir -p -- "$(dirname -- "$2")"
mkdir -- "$2"
out="$(cd -- "$2" && pwd)"

mkdir -- "${out}/source" "${out}/bin"
git -C "${repo_root}" archive "${revision}" | tar -x -C "${out}/source"
packages=(-p hn-code-master -p hn-code-cli)
binaries=(hn-code-master hn-code)
if [[ -d "${out}/source/crates/binaries/script-host" ]]; then
	packages+=(-p hn-code-script-host)
	binaries+=(hn-code-script-host)
fi
(
	cd -- "${out}/source"
	SQLX_OFFLINE=1 CARGO_TARGET_DIR="${out}/target" cargo build --release --locked "${packages[@]}"
)
for binary in "${binaries[@]}"; do
	install -m755 -- "${out}/target/release/${binary}" "${out}/bin/${binary}"
done
rm -rf -- "${out}/source" "${out}/target"
printf '%s\n' "${revision}" >"${out}/revision"
echo "${out}/bin"
