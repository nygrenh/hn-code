#!/usr/bin/env bash
# Generate or check one crate's offline SQLx metadata (<crate dir>/.sqlx).
#
# usage: scripts/sqlx-prepare.sh -p <package> [--check]
#
# Builds a scratch SQLite database from <crate dir>/migrations (empty if the
# crate has none), then runs `cargo sqlx prepare` from the crate directory so
# the metadata lands in the crate's own .sqlx/.
#
# `cargo sqlx prepare` touches only the target crate, but its env (database URL,
# metadata dir) differs from a normal build, so dependencies with `query!`
# macros would recompile and leak their entries into the output. The script
# first builds the dependencies under the exact same env so they stay cached.
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd -- "${script_dir}/.." && pwd)"
cd "${repo_root}"

package=""
check=0
while [[ $# -gt 0 ]]; do
	case "$1" in
	-p | --package)
		package="${2:-}"
		shift 2
		;;
	--check)
		check=1
		shift
		;;
	*)
		echo "usage: $0 -p <package> [--check]" >&2
		exit 2
		;;
	esac
done
if [[ -z "${package}" ]]; then
	echo "usage: $0 -p <package> [--check]" >&2
	exit 2
fi

# Re-run inside the Nix environment when the repository tools are missing.
if ! command -v cargo-sqlx >/dev/null 2>&1; then
	exec nix develop --command "${BASH_SOURCE[0]}" "$@"
fi

manifest="$(cargo metadata --no-deps --format-version 1 |
	python3 -I -c '
import json, sys
name = sys.argv[1]
for pkg in json.load(sys.stdin)["packages"]:
    if pkg["name"] == name:
        print(pkg["manifest_path"])
        break
' "${package}")"
if [[ -z "${manifest}" ]]; then
	echo "unknown package: ${package}" >&2
	exit 1
fi
crate_dir="$(dirname -- "${manifest}")"

scratch="$(mktemp -d)"
trap 'rm -rf -- "${scratch}"' EXIT
export DATABASE_URL="sqlite://${scratch}/prepare.db"
# Prepare must compile the macros against the live scratch database.
export SQLX_OFFLINE=false

sqlx database create
if [[ -d "${crate_dir}/migrations" ]]; then
	sqlx migrate run --source "${crate_dir}/migrations"
fi

cd "${crate_dir}"
target_dir="$(cargo metadata --no-deps --format-version 1 |
	python3 -I -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')"
# Directory names mirror cargo-sqlx's internal layout.
if [[ "${check}" -eq 1 ]]; then
	metadata_dir="${target_dir}/sqlx-prepare-check"
else
	metadata_dir="${crate_dir}/.sqlx"
fi
mkdir -p -- "${target_dir}/sqlx-tmp" "${metadata_dir}"
SQLX_TMP="${target_dir}/sqlx-tmp" SQLX_OFFLINE_DIR="${metadata_dir}" \
	cargo check --all-targets --all-features
if [[ "${check}" -eq 1 ]]; then
	cargo sqlx prepare --check -- --all-targets --all-features
else
	cargo sqlx prepare -- --all-targets --all-features
	# Match the repository JSON formatter so regeneration leaves no diff.
	oxfmt --config "${repo_root}/.oxfmtrc.jsonc" "${crate_dir}/.sqlx"
fi
