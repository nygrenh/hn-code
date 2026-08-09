#!/usr/bin/env bash
set -euo pipefail

export SQLX_OFFLINE=1

echo "Applying hk's fix-capable actions..."
hk fix --all
hk run tau-conventions --all --fix

echo "Running the full hk checks..."
hk check --all --check

echo "Running Tau convention checks..."
hk run tau-conventions --all --check

echo "All hk checks passed."
