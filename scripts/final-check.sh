#!/usr/bin/env bash
set -euo pipefail

echo "Applying hk's fix-capable actions..."
hk fix --all

echo "Running the full hk checks..."
hk check --all --check

echo "Running Tau convention checks..."
hk run tau-conventions --all --check

echo "All hk checks passed."
