#!/usr/bin/env bash
# Runs the env-nix tests that need a real Nix, offline and against a private store.
# Run as: nix develop --command scripts/test_real_nix.sh
#
# In a user namespace the private store is mounted over /nix, so nothing reaches the
# machine's own store, its garbage collection roots or its Nix settings.
set -euo pipefail

script="$(realpath -- "${BASH_SOURCE[0]}")"

fail() {
	echo "test_real_nix: $1" >&2
	exit 1
}

# The part inside the namespace: mounts the private store, checks it, runs the tests.
if [[ "${1:-}" == --inside ]]; then
	[[ $# -eq 5 ]] || fail "--inside is internal"
	private="$2" program="$3" user="$4" group="$5"
	mount --bind "${private}/nix" /nix
	if [[ -d /etc/nix ]]; then
		mount --bind "${private}/etc" /etc/nix
	fi
	# Without both, a test would write to the machine's store.
	[[ -e "/nix/$(basename -- "${private}")" && /nix/store -ef "${private}/nix/store" ]] ||
		fail "the private store is not mounted over /nix; nothing was run"
	exec unshare --user --map-user="${user}" --map-group="${group}" \
		env -i PATH="${PATH}" HOME="${private}/home" TMPDIR="${private}/tmp" \
		HN_CODE_TEST_REAL_NIX=1 timeout 300 "${program}" real:: --test-threads 1 --nocapture
fi

[[ "$(uname -s)" == Linux ]] || fail "needs Linux"
for tool in cargo nix git unshare mount timeout ldd; do
	command -v "${tool}" >/dev/null || fail "${tool} is missing; run inside: nix develop"
done
unshare --user --map-root-user --mount --net true 2>/dev/null ||
	fail "this system does not allow unprivileged user namespaces, which keep the tests off the shared store"

cd "$(dirname -- "${script}")/.."
export SQLX_OFFLINE=1
program="$(cargo test --locked -p hn-code-env-nix --test env_nix --no-run --message-format=json |
	sed -n 's/.*"name":"env_nix".*"executable":"\([^"]*\)".*/\1/p')"
[[ -x "${program}" ]] || fail "the test program was not built"

# Every program the tests and this script start, found without the shell's own additions.
path=""
files=("$(realpath /bin/sh)")
for tool in bash git nix install env unshare mount timeout; do
	found="$(realpath -- "$(command -v "${tool}")")"
	files+=("${found}")
	path+="${path:+:}$(dirname -- "$(command -v "${tool}")"):$(dirname -- "${found}")"
done
mapfile -t paths < <(
	{
		printf '%s\n' "${files[@]}"
		ldd "${program}"
	} | grep -o '/nix/store/[^/ ]*' | sort -u
)

private=""
child=""
cleanup() {
	# Stopped first, or it would go on writing to the directory.
	if [[ -n "${child}" ]]; then
		kill "${child}" 2>/dev/null || true
		wait "${child}" 2>/dev/null || true
	fi
	if [[ -n "${private}" ]]; then
		# Store paths are read-only.
		chmod -R u+w -- "${private}"
		rm -rf -- "${private}"
	fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
private="$(realpath -- "$(mktemp -d "${TMPDIR:-/tmp}/hn-code-real-nix.XXXXXXXX")")"
mkdir "${private}"/{etc,home,tmp}
printf 'experimental-features = nix-command flakes\nsubstituters =\n' >"${private}/etc/nix.conf"

# Waits for the last background job; unlike a foreground one, a signal interrupts it.
finish() {
	local status=0
	child=$!
	wait "${child}" || status=$?
	child=""
	return "${status}"
}

# Only reads the machine's store; `--no-check-sigs` because the target trusts no key.
env -u NIX_CONFIG HOME="${private}/home" XDG_CACHE_HOME="${private}/home/cache" \
	XDG_CONFIG_HOME="${private}/home/config" XDG_STATE_HOME="${private}/home/state" \
	XDG_DATA_HOME="${private}/home/data" NIX_USER_CONF_FILES="${private}/etc/nix.conf" \
	nix --extra-experimental-features nix-command --offline copy --quiet --no-check-sigs \
	--to "local?root=${private}" "${paths[@]}" &
finish
mkdir -p "${private}/nix/var/nix/gcroots/auto"
touch "${private}/nix/$(basename -- "${private}")"

PATH="${path}" unshare --user --map-root-user --mount --net \
	bash "${script}" --inside "${private}" "${program}" "$(id -u)" "$(id -g)" &
finish
