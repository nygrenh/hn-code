#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

# Append a line to a shell rc file once, creating the file if needed.
add_line() {
	local file="$1" line="$2"

	touch "$file"
	grep -qxF "$line" "$file" || printf '%s\n' "$line" >>"$file"
}

# Reinstall so a rebuilt container picks up the current flake instead of
# failing on an already-installed profile entry.
install_package() {
	local name="$1" installable="$2"

	nix profile remove "$name" >/dev/null 2>&1 || true
	nix profile install "$installable"
}

install_package direnv nixpkgs#direnv

# nix-direnv caches the dev shell and registers a GC root for it. Without it,
# plain `use flake` re-evaluates every entry and GC can delete the shell mid-use.
install_package nix-direnv nixpkgs#nix-direnv

# Installs the flake's toolchain into the user profile, not just the dev
# shell — direnv only reaches inside the repo, so processes started
# elsewhere (VS Code server, CLI agents) need this for cargo/rustc.
install_package dev-tools .#dev-tools

mkdir -p "$HOME/.config/direnv"
# shellcheck disable=SC2016 # written literally; expanded when direnv sources it
add_line "$HOME/.config/direnv/direnvrc" 'source "$HOME/.nix-profile/share/nix-direnv/direnvrc"'

for rc in "$HOME/.profile" "$HOME/.bashrc" "$HOME/.zshrc"; do
	# VS Code probes a login shell in $HOME to build its server env; export
	# the profile here so rust-analyzer sees the toolchain.
	# shellcheck disable=SC2016 # written literally; expanded when the rc file is sourced
	add_line "$rc" 'export PATH="$HOME/.nix-profile/bin:$PATH"'
done

# shellcheck disable=SC2016 # written literally; expanded when the rc file is sourced
add_line "$HOME/.bashrc" 'eval "$(direnv hook bash)"'
# shellcheck disable=SC2016 # written literally; expanded when the rc file is sourced
add_line "$HOME/.zshrc" 'eval "$(direnv hook zsh)"'

direnv allow .

# Populate the dev shell (and generate hk.pkl) once up front, then install
# the Git hooks.
nix develop --command hk install
