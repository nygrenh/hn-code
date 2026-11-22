#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd -- "${script_dir}/.." && pwd)"
script_path="${script_dir}/${BASH_SOURCE[0]##*/}"
state_dir="${repo_root}/.tau"
layout_file="${state_dir}/zellij-layout.kdl"
session_name="${TAU_ZELLIJ_SESSION:-tau-dev}"
watch_arguments=(-w crates -w Cargo.toml -w Cargo.lock -e rs -e toml -r)

die() {
	printf 'tau-dev: %s\n' "$*" >&2
	exit 1
}

require_command() {
	command -v "$1" >/dev/null 2>&1 || die "$1 is required"
}

tau() {
	cargo run --quiet -p tau-cli --bin tau -- "$@"
}

# The first `"id"` of a one-line JSON answer: the listed or created entity.
json_id() {
	local id
	id="$(grep -o '"id":"[^"]*"' || true)"
	id="${id%%$'\n'*}"
	id="${id#\"id\":\"}"
	printf '%s' "${id%\"}"
}

# Pairs the CLI with the running master once, then makes sure a project, a
# profile and a session exist. Runs inside the Nix environment.
ensure_client() {
	local deadline output project profile
	deadline=$((SECONDS + 300))
	# admin.sock appears once the master accepts connections.
	while [[ ! -S "${TAU_DATA_DIR}/admin.sock" ]]; do
		((SECONDS < deadline)) || die "master did not start within 300 seconds"
		sleep 1
	done
	output="$(tau --json masters ls)" || die "masters ls failed: ${output}"
	if [[ "${output}" == *'"masters":[]'* ]]; then
		cargo run --quiet -p tau-master -- invite --label dev | tau masters add --label dev ||
			die "pairing failed"
	fi
	output="$(tau --json projects ls)" || die "projects ls failed: ${output}"
	project="$(printf '%s' "${output}" | json_id)"
	if [[ -z "${project}" ]]; then
		output="$(tau --json projects add tau "${repo_root}")" || die "projects add failed: ${output}"
		project="$(printf '%s' "${output}" | json_id)"
	fi
	output="$(tau --json profiles ls)" || die "profiles ls failed: ${output}"
	profile="$(printf '%s' "${output}" | json_id)"
	if [[ -z "${profile}" ]]; then
		output="$(printf '%s\n' "${TAU_OPENAI_API_KEY}" | tau --json profiles add dev \
			--provider openai --model "${TAU_OPENAI_MODEL}" --base-url "${TAU_OPENAI_BASE_URL}")" ||
			die "profiles add failed: ${output}"
		profile="$(printf '%s' "${output}" | json_id)"
	fi
	output="$(tau --json sessions ls --limit 1)" || die "sessions ls failed: ${output}"
	if [[ "${output}" == *'"sessions":[]'* ]]; then
		tau sessions new --project "${project}" --mode agent --profile "${profile}" >/dev/null ||
			die "sessions new failed"
	fi
}

master_pane() {
	cd -- "${repo_root}"
	export TAU_LOG_FILE="${TAU_DATA_DIR}/logs/master.log"
	exec nix develop --command watchexec --no-process-group "${watch_arguments[@]}" -- cargo run -p tau-master
}

client_chat() {
	cd -- "${repo_root}"
	export TAU_LOG_FILE="${TAU_DATA_DIR}/logs/cli.log"
	ensure_client
	# --no-process-group: otherwise the TUI is not in the terminal's foreground
	# group, and its stdin reads stop the process with SIGTTIN.
	exec watchexec --no-process-group "${watch_arguments[@]}" -- cargo run --quiet -p tau-cli --bin tau
}

client_pane() {
	cd -- "${repo_root}"
	exec nix develop --command bash "${script_path}" __client-chat
}

case "${1:-}" in
__master)
	master_pane
	;;
__client)
	client_pane
	;;
__client-chat)
	client_chat
	;;
--help | -h)
	printf 'Usage: %s [--dry-run]\n' "${0##*/}"
	printf 'Starts (always fresh) the %s Zellij development session.\n' "${session_name}"
	exit 0
	;;
"" | --dry-run) ;;
*) die "unknown argument: $1" ;;
esac

require_command nix
require_command zellij
[[ "${session_name}" =~ ^[[:alnum:]_-]+$ ]] || die "TAU_ZELLIJ_SESSION contains invalid characters"

# Default to a local OpenAI-compatible server; the dev profile is created from
# these once and then lives in the master database.
export TAU_OPENAI_API_KEY="${TAU_OPENAI_API_KEY:-local}"
export TAU_OPENAI_MODEL="${TAU_OPENAI_MODEL:-qwen3.8-27b}"
export TAU_OPENAI_BASE_URL="${TAU_OPENAI_BASE_URL:-http://127.0.0.1:30000}"

# sqlx's query tracing stays at warn: its debug output drowns everything else.
export TAU_LOG="${TAU_LOG:-debug,sqlx=warn}"

umask 077
mkdir -p -- "${state_dir}"
chmod 700 -- "${state_dir}"

export SQLX_OFFLINE=1
export CARGO_TARGET_DIR="${repo_root}/.local/cargo-target"
export TAU_DATA_DIR="${state_dir}/master"
export TAU_CONFIG_DIR="${state_dir}/client"
export TAU_LISTEN="127.0.0.1:4321"

escaped_script="${script_path//\\/\\\\}"
escaped_script="${escaped_script//\"/\\\"}"
escaped_root="${repo_root//\\/\\\\}"
escaped_root="${escaped_root//\"/\\\"}"
layout="layout {
    tab name=\"tau\" cwd=\"${escaped_root}\" {
        pane split_direction=\"vertical\" {
            pane name=\"master\" command=\"${escaped_script}\" {
                args \"__master\"
            }
            pane name=\"chat\" command=\"${escaped_script}\" focus=true {
                args \"__client\"
            }
        }
    }
}"

layout_temporary="${layout_file}.$$"
printf '%s\n' "${layout}" >"${layout_temporary}"
chmod 600 "${layout_temporary}"
mv -f -- "${layout_temporary}" "${layout_file}"

if [[ "${1:-}" == "--dry-run" ]]; then
	printf 'session=%s\nstate=%s\ndata_dir=%s\nconfig_dir=%s\n' \
		"${session_name}" "${state_dir}" "${TAU_DATA_DIR}" "${TAU_CONFIG_DIR}"
	printf '%s\n' "${layout}"
	exit 0
fi

# Never attach to an existing session: Zellij's session resurrection rewrites
# pane commands to the bare leaf binaries, dropping this script's environment
# and watchexec reloads. Always recreate from our own layout.
zellij kill-session "${session_name}" >/dev/null 2>&1 || true
zellij delete-session "${session_name}" >/dev/null 2>&1 || true

exec zellij --session "${session_name}" --new-session-with-layout "${layout_file}"
