#!/usr/bin/env bash
set -euo pipefail

repo_root="$(git rev-parse --show-toplevel)"
cd "${repo_root}"

hooks=(pre-commit post-commit hn-code-conventions)

for hook in "${hooks[@]}"; do
	key="hook.hk-${hook}.command"
	expected="hk run ${hook} --from-hook"
	actual="$(git config --local --get "${key}" 2>/dev/null || true)"

	if [[ "${actual}" != "${expected}" ]]; then
		printf 'hk hook %s is not installed with the required command\n' "${hook}" >&2
		printf 'expected: %s\n' "${expected}" >&2
		printf 'actual:   %s\n' "${actual:-<missing>}" >&2
		exit 1
	fi
done
