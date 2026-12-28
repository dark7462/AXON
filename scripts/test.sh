#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
cargo fmt --all --check
cargo check --locked --workspace
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
tools=.venv/bin
if [[ "${OS:-}" == Windows_NT ]]; then
    tools=.venv/Scripts
    cargo test --locked --workspace -- --include-ignored
else
    cargo test --locked --workspace
fi
"$tools/ruff" format --check python
"$tools/ruff" check python
"$tools/ty" check --python .venv python/*.py
"$tools/python" -m pytest -q python
