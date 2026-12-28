#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --locked --features ui-smoke
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export AXON_HOME="$work/profile" AXON_LIVE_TEST=1
target/debug/axon "$work" 2>&1 | tee "$work/live.log"
grep -q "AXON LIVE DETACH" "$work/live.log"
AXON_LIVE_REOPEN=1 target/debug/axon "$work/training.ipynb" 2>&1 | tee "$work/reopen.log"
grep -q "AXON LIVE PASS" "$work/reopen.log"
