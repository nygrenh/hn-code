#!/usr/bin/env bash
set -euo pipefail

repo_root="$(git rev-parse --show-toplevel)"
cd "${repo_root}"

if [[ ! -e .git ]]; then
	printf 'cannot install hk hooks outside a Git worktree\n' >&2
	exit 1
fi

# hk 1.51 still emits an environment-variable bypass in its generated Git
# config. Install its config-based hooks, then replace those commands with the
# unconditional form required by this repository.
hk install --force-local

for hook in pre-commit post-commit hn-code-conventions; do
	git config --local --replace-all "hook.hk-${hook}.command" "hk run ${hook} --from-hook"
	git config --local --replace-all "hook.hk-${hook}.event" "${hook}"
done

# Keep the assertion read-only and independent from the fix-capable install.
"${repo_root}/scripts/check-hk-hooks.sh"
