#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd -- "${script_dir}/.." && pwd)"
script_path="${script_dir}/${BASH_SOURCE[0]##*/}"
state_dir="${repo_root}/.hn-code"
layout_file="${state_dir}/zellij-layout.kdl"
session_name="${HN_CODE_ZELLIJ_SESSION:-hn-code-dev}"
watch_arguments=(-w crates -w Cargo.toml -w Cargo.lock -e rs -e toml -r)

die() {
	printf 'hn-code-dev: %s\n' "$*" >&2
	exit 1
}

require_command() {
	command -v "$1" >/dev/null 2>&1 || die "$1 is required"
}

hn-code() {
	cargo run --quiet -p hn-code-cli --bin hn-code -- "$@"
}

# Waits for the master pane's server, then makes sure a connection, a model, a
# project and a session exist. Rerunning changes nothing that exists.
ensure_client() {
	local deadline
	deadline=$((SECONDS + 300))
	# admin.sock appears once the master accepts connections.
	while [[ ! -S "${HN_CODE_DATA_DIR}/admin.sock" ]]; do
		((SECONDS < deadline)) || die "master did not start within 300 seconds"
		sleep 1
	done
	printf '%s\n' "${HN_CODE_OPENAI_API_KEY}" | hn-code setup --non-interactive --local-master \
		--device-name dev \
		--provider openai --model "${HN_CODE_OPENAI_MODEL}" --base-url "${HN_CODE_OPENAI_BASE_URL}" \
		--profile-name dev --api-key-stdin \
		--project-path "${repo_root}" --project-name hn-code --mode agent ||
		die "hn-code setup failed"
}

master_pane() {
	cd -- "${repo_root}"
	export HN_CODE_LOG_FILE="${HN_CODE_DATA_DIR}/logs/master.log"
	exec nix develop --command watchexec --no-process-group "${watch_arguments[@]}" -- bash "${script_path}" __master-run
}

# The master runs scripts in the helper beside its own executable, so both are rebuilt.
# exec keeps one process, which the restart signal of watchexec must reach.
master_run() {
	cd -- "${repo_root}"
	cargo build -p hn-code-script-host
	exec cargo run -p hn-code-master
}

client_chat() {
	cd -- "${repo_root}"
	export HN_CODE_LOG_FILE="${HN_CODE_DATA_DIR}/logs/cli.log"
	ensure_client
	# --no-process-group: otherwise the TUI is not in the terminal's foreground
	# group, and its stdin reads stop the process with SIGTTIN.
	exec watchexec --no-process-group "${watch_arguments[@]}" -- cargo run --quiet -p hn-code-cli --bin hn-code
}

client_pane() {
	cd -- "${repo_root}"
	exec nix develop --command bash "${script_path}" __client-chat
}

case "${1:-}" in
__master)
	master_pane
	;;
__master-run)
	master_run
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
[[ "${session_name}" =~ ^[[:alnum:]_-]+$ ]] || die "HN_CODE_ZELLIJ_SESSION contains invalid characters"

# Default to a local OpenAI-compatible server; the dev profile is created from
# these once and then lives in the master database.
export HN_CODE_OPENAI_API_KEY="${HN_CODE_OPENAI_API_KEY:-local}"
export HN_CODE_OPENAI_MODEL="${HN_CODE_OPENAI_MODEL:-qwen3.8-27b}"
export HN_CODE_OPENAI_BASE_URL="${HN_CODE_OPENAI_BASE_URL:-http://127.0.0.1:30000}"

# sqlx's query tracing stays at warn: its debug output drowns everything else.
export HN_CODE_LOG="${HN_CODE_LOG:-debug,sqlx=warn}"

umask 077
mkdir -p -- "${state_dir}"
chmod 700 -- "${state_dir}"

export SQLX_OFFLINE=1
export CARGO_TARGET_DIR="${repo_root}/.local/cargo-target"
export HN_CODE_DATA_DIR="${state_dir}/master"
export HN_CODE_CONFIG_DIR="${state_dir}/client"
export HN_CODE_LISTEN="127.0.0.1:4321"

escaped_script="${script_path//\\/\\\\}"
escaped_script="${escaped_script//\"/\\\"}"
escaped_root="${repo_root//\\/\\\\}"
escaped_root="${escaped_root//\"/\\\"}"
layout="layout {
    tab name=\"hn-code\" cwd=\"${escaped_root}\" {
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
		"${session_name}" "${state_dir}" "${HN_CODE_DATA_DIR}" "${HN_CODE_CONFIG_DIR}"
	printf '%s\n' "${layout}"
	exit 0
fi

# Never attach to an existing session: Zellij's session resurrection rewrites
# pane commands to the bare leaf binaries, dropping this script's environment
# and watchexec reloads. Always recreate from our own layout.
zellij kill-session "${session_name}" >/dev/null 2>&1 || true
zellij delete-session "${session_name}" >/dev/null 2>&1 || true

exec zellij --session "${session_name}" --new-session-with-layout "${layout_file}"
