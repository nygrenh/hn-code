# Coding sessions

Tau keeps coding work in a Git worktree associated with a session. Tool calls
can request human approval; after execution, files and commits remain
available for review. The CLI's explicit workspace commands are
`workspace-status`, `workspace-commit`, `workspace-apply`, `workspace-output`,
and `workspace-cleanup`. `approval-list` and `approval-respond` inspect and
resolve pending tool approvals. Use `tau-cli --help` for argument details.

## Review and apply

1. Start or resume a session and handle tool approval prompts. Approvals are
   tied to a particular approval and tool-call identity; choose approve or deny
   explicitly.
2. Run `workspace-status` to inspect the retained worktree and its diff.
3. Run `workspace-output @output` to read the latest command output, or
   `workspace-output <relative-path>` to read a bounded UTF-8 workspace file.
4. Run `workspace-commit <message>` when the reviewed changes should become a
   workspace commit. This is an explicit action; it stages all worktree
   changes and runs normal Git hooks.
5. Run `workspace-apply` to fast-forward the configured destination checkout.
   Apply refuses a dirty destination or one whose HEAD moved from the recorded
   workspace base; it uses Git's fast-forward-only merge and normal hooks.
   Resolve that state and review again before retrying. A hook may fail after
   Git has moved HEAD, so inspect destination status and HEAD before retrying.
6. Run `workspace-cleanup` when the workspace is no longer needed. Cleanup
   removes only an unchanged workspace; changed files and unapplied commits
   are preserved for review.

Workspace state is durable across master restarts. Starting or finishing a
chat does not imply applying or deleting its workspace. Keep the workspace
until its changes have been applied or deliberately preserved elsewhere.
Cleanup does not force-remove modified files or unapplied commits. There is no
cleanup option that bypasses these checks.

## Configuration and permissions

Local execution is disabled unless `TAU_EXEC_REPOSITORY` is set. Configure
`TAU_EXEC_WORKSPACE` for the workspace name,
`TAU_EXEC_WORKTREE_ROOT` for retained Git worktrees, and `TAU_EXEC_BLOB_ROOT`
for output artifacts. `TAU_EXEC_MAX_CONCURRENT` sets the worker limit and
defaults to 2. Requests identify the configured workspace and starting
revision. The master prepares a per-session worktree lazily before the first
model request that needs workspace context; a journal preserves the workspace
metadata across restarts.

Workspace commands run as the Tau master process user and inherit host-level
authority according to the execution implementation. They are not run inside
an OS sandbox. Do not configure a workspace or pair a client unless its user
and model-assisted commands are trusted with that repository and host access.

Paired clients share one trust domain. Any paired client allowed to use the
session can inspect its retained workspace and submit approval decisions;
there is no per-client workspace ACL. Keep the master listener and pairing
credentials restricted to trusted operators.

## Operational limits

Direct `execute` requests use argv. The model's `run_command` tool explicitly
runs `/bin/sh -c`, so it supports shell operators and redirects inside the
session worktree. Both run with the master process user's host permissions.

Tool approval waits are bounded and the advertised deadline reflects the
master's model timeout. With default settings an approval expires after
15 seconds; denial, disconnection, cancellation, or expiry prevents execution.
Approval decisions are recorded before an approved tool runs.

In chat, use `/approvals`, `/approve <approval-id> <tool-call-id>`,
`/deny <approval-id> <tool-call-id>`, `/workspace`, `/output @output`, and
`/checkpoints` to inspect or control the active session.

Apply is a fast-forward operation with clean-destination and ancestry checks;
it does not merge divergent histories. Cleanup intentionally leaves changed
files and commits that have not been applied. Inspect `workspace-status`
before deciding how to preserve or discard retained work.
