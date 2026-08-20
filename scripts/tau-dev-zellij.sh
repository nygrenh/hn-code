#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd -- "${script_dir}/.." && pwd)"
script_path="${script_dir}/${BASH_SOURCE[0]##*/}"
state_dir="${repo_root}/.tau"
master_keys="${state_dir}/master-keys"
client_keys="${state_dir}/client-keys"
master_identity="${master_keys}/master.identity"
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

# Waits until the master's listener actually accepts TCP connections.
#
# The master writes its identity file (which client_pane polls for) before
# it binds its listener, so polling only for that file loses a narrow race:
# a client can start pairing before the master is ready to accept it, which
# permanently kills the chat pane (pairing codes are single-use, and nothing
# restarts a pane whose command has exited).
#
# This raw connect-and-immediately-close is exactly the shape of "connection
# that never completes a handshake" that used to crash the whole master; it
# stays safe only because crates/binaries/master/src/lib.rs's accept loop
# treats a per-attempt accept/handshake fault as non-fatal (see the
# transport_server::ErrorKind::Accept case in serve_with_shutdown). If that
# ever regresses, this probe will bring the master down on every startup.
wait_for_master_listening() {
	local url="$1" host port deadline
	url="${url#*://}"
	host="${url%%:*}"
	port="${url##*:}"
	deadline=$((SECONDS + 180))
	while ! (exec 3<>"/dev/tcp/${host}/${port}") 2>/dev/null; do
		if ((SECONDS >= deadline)); then
			die "master was not accepting connections within 180 seconds"
		fi
		sleep 0.2
	done
	exec 3>&- 2>/dev/null || true
}

# Reads a saved session id, reuses the most recently created master session,
# or creates one as a last resort, then exports TAU_SESSION_ID. Runs inside
# the Nix environment; requires cargo.
#
# A developer intentionally running two shells against two different sessions
# sets TAU_DEV_SESSION_ID_OVERRIDE, which is used as-is and never written to
# the shared cache file (so it can't steal the other shell's cached session).
ensure_session_id() {
	if [[ -n "${TAU_DEV_SESSION_ID_OVERRIDE:-}" ]]; then
		if [[ ! "${TAU_DEV_SESSION_ID_OVERRIDE}" =~ ^[[:xdigit:]]{8}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{12}$ ]]; then
			die "TAU_DEV_SESSION_ID_OVERRIDE is not a valid session id"
		fi
		TAU_SESSION_ID="${TAU_DEV_SESSION_ID_OVERRIDE}"
		export TAU_SESSION_ID
		return
	fi

	# A saved session id only means something if the database it names a
	# session in still exists; a wiped-and-recreated .tau (which this dev
	# workflow hits often) leaves a validly-formatted but orphaned id that
	# would otherwise fail confusingly deep inside replica load/resume.
	if [[ -f "${TAU_DEV_SESSION_FILE}" && -f "${state_dir}/tau-session.db" ]]; then
		IFS= read -r TAU_SESSION_ID <"${TAU_DEV_SESSION_FILE}" || true
		if [[ "${TAU_SESSION_ID:-}" =~ ^[[:xdigit:]]{8}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{12}$ ]]; then
			export TAU_SESSION_ID
			return
		fi
		unset TAU_SESSION_ID
		printf 'Ignored invalid saved session id\n' >&2
	else
		rm -f -- "${TAU_DEV_SESSION_FILE}"
	fi

	local output temporary
	# The master now allows more than one session, so a missing cache entry
	# no longer means "no session exists yet": reuse the most recently
	# created session (list-sessions is ordered oldest-first, so the last
	# entry of a full listing is the newest) rather than silently
	# accumulating a fresh throwaway session on every cache miss.
	output="$(cargo run --quiet -p tau-cli -- list-sessions --page-sessions 128 2>&1)" || die "list-sessions failed: ${output}"
	TAU_SESSION_ID="$(printf '%s\n' "${output}" | grep -o '"session_id":"[^"]*"' | tail -n1 | sed 's/.*:"//; s/"$//')"

	if [[ -z "${TAU_SESSION_ID:-}" ]]; then
		output="$(cargo run --quiet -p tau-cli -- create-session 2>&1)" || die "create-session failed: ${output}"
		TAU_SESSION_ID="$(printf '%s\n' "${output}" | sed -n 's/.*"session_id":"\([^"]*\)".*/\1/p')"
	fi
	[[ -n "${TAU_SESSION_ID:-}" ]] || die "could not determine a session id: ${output}"
	export TAU_SESSION_ID

	temporary="${TAU_DEV_SESSION_FILE}.$$"
	(umask 077 && printf '%s\n' "${TAU_SESSION_ID}" >"${temporary}")
	chmod 600 "${temporary}"
	mv -f -- "${temporary}" "${TAU_DEV_SESSION_FILE}"
}

master_pane() {
	cd -- "${repo_root}"
	export TAU_KEY_STORE="${master_keys}"
	export TAU_LOG_FILE="${state_dir}/logs/master.log"
	exec nix develop --command watchexec --no-process-group "${watch_arguments[@]}" -- cargo run -p tau-master
}

client_chat() {
	cd -- "${repo_root}"
	export TAU_LOG_FILE="${state_dir}/logs/chat.log"
	ensure_session_id
	printf 'TAU_SESSION_ID=%s\n' "${TAU_SESSION_ID}"
	# --no-process-group: watchexec otherwise runs the command in its own
	# process group, which is never made the terminal's foreground group.
	# The REPL's stdin reads then raise SIGTTIN and the process silently
	# stops (visible as state "T" in ps) the moment it waits for input.
	exec watchexec --no-process-group "${watch_arguments[@]}" -- cargo run --quiet -p tau-cli -- chat
}

client_pane() {
	local deadline header master_key
	cd -- "${repo_root}"
	export TAU_KEY_STORE="${client_keys}"
	deadline=$((SECONDS + 180))
	while [[ ! -f "${master_identity}" ]]; do
		if ((SECONDS >= deadline)); then
			die "master identity was not created within 180 seconds"
		fi
		sleep 1
	done
	wait_for_master_listening "${TAU_MASTER_URL}"

	header="$(od -An -v -tx1 -N5 -- "${master_identity}" | tr -d ' \n')"
	[[ "${header}" == "5441554901" ]] || die "master identity has an unsupported format"
	master_key="$(od -An -v -tx1 -j37 -N32 -- "${master_identity}" | tr -d ' \n')"
	[[ "${master_key}" =~ ^[[:xdigit:]]{64}$ ]] || die "master identity has an invalid public key"
	export TAU_MASTER_STATIC_KEY="${master_key}"

	printf 'Master public key: %s\n' "${TAU_MASTER_STATIC_KEY}"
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

# Default to the local ninfer OpenAI-compatible server. Explicit environment
# values continue to select another provider without changing this script.
export TAU_OPENAI_API_KEY="${TAU_OPENAI_API_KEY:-local}"
export TAU_OPENAI_MODEL="${TAU_OPENAI_MODEL:-qwen3.8-27b}"
export TAU_OPENAI_BASE_URL="${TAU_OPENAI_BASE_URL:-http://127.0.0.1:30000}"

# Debug logging by default in dev so both sides show what's happening.
# sqlx's own query tracing is kept at warn: its debug output is multi-KB
# per query and drowns out everything else in both the logs and the panes.
export TAU_LOG="${TAU_LOG:-debug,sqlx=warn}"

umask 077
mkdir -p -- "${master_keys}" "${client_keys}" "${state_dir}/worktrees" "${state_dir}/blobs" "${state_dir}/logs"
chmod 700 -- "${state_dir}" "${master_keys}" "${client_keys}" "${state_dir}/worktrees" "${state_dir}/blobs" "${state_dir}/logs"

export SQLX_OFFLINE=1
export CARGO_TARGET_DIR="${repo_root}/.local/cargo-target"
export TAU_SESSION_DATABASE="sqlite://${state_dir}/tau-session.db?mode=rwc"
export TAU_REPLICA_DATABASE="sqlite://${state_dir}/tau-replica.db?mode=rwc"
export TAU_KEY_STORE_BACKEND=filesystem
export TAU_CREDENTIAL_BACKEND=filesystem
export TAU_KEY_STORE="${master_keys}"
export TAU_MASTER_URL="ws://127.0.0.1:4321"
export TAU_EXEC_REPOSITORY="${repo_root}"
export TAU_EXEC_WORKSPACE=tau
export TAU_EXEC_WORKTREE_ROOT="${state_dir}/worktrees"
export TAU_EXEC_BLOB_ROOT="${state_dir}/blobs"
export TAU_DEV_SESSION_FILE="${state_dir}/session-id"
unset TAU_SESSION_ID

# The master and client deliberately use different filesystem credential stores.
# The internal pane entry points override this shared value before opening them.
if [[ -z "${TAU_PAIRING_CODE:-}" ]]; then
	TAU_PAIRING_CODE="$(nix develop --command openssl rand -hex 32)"
	export TAU_PAIRING_CODE
fi
[[ "${TAU_PAIRING_CODE}" =~ ^[[:xdigit:]]{64}$ ]] || die "TAU_PAIRING_CODE must contain 64 hexadecimal characters"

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
	printf 'session=%s\nstate=%s\nmaster_database=%s\nreplica_database=%s\n' \
		"${session_name}" "${state_dir}" "${TAU_SESSION_DATABASE}" "${TAU_REPLICA_DATABASE}"
	printf '%s\n' "${layout}"
	exit 0
fi

# Never attach to a possibly-existing session. Zellij continuously
# re-serializes a live session's state for crash recovery (session
# resurrection), and that serialization *rewrites* each pane's command to
# whatever leaf binary it discovers running (e.g. the bare compiled
# tau-master, skipping nix/watchexec/cargo) marked start_suspended. This
# happens to a healthy session within seconds, not just after a crash: an
# attach (even forced) then replays that stale, unwrapped command instead
# of this script's master_pane()/client_chat(), silently losing
# TAU_KEY_STORE/TAU_LOG_FILE/watchexec live-reload. Always killing and
# recreating from our own layout file is the only way to guarantee the
# panes run what this script actually intends.
zellij kill-session "${session_name}" >/dev/null 2>&1 || true
zellij delete-session "${session_name}" >/dev/null 2>&1 || true

exec zellij --session "${session_name}" --new-session-with-layout "${layout_file}"
