#!/usr/bin/env bash
set -euo pipefail

# Install direnv itself so new shells can auto-load the flake's dev shell.
nix profile install nixpkgs#direnv

# Hook direnv into interactive shells. Without this, `cargo`, `hk`, etc. are
# only on PATH inside an explicit `nix develop` and new terminals can't see
# them.
touch "$HOME/.bashrc"
grep -q 'direnv hook bash' "$HOME/.bashrc" || echo 'eval "$(direnv hook bash)"' >>"$HOME/.bashrc"

touch "$HOME/.zshrc"
grep -q 'direnv hook zsh' "$HOME/.zshrc" || echo 'eval "$(direnv hook zsh)"' >>"$HOME/.zshrc"

cd "$(dirname "$0")/.."
direnv allow .

# Populate the dev shell (and generate hk.pkl) once up front, then install
# the Git hooks.
nix develop --command hk install
