#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
venv="$PWD/share/axon/venv"
if [[ ! -e "$venv" ]]; then uv venv --no-project --python 3.13 "$venv"; fi
[[ -f "$venv/pyvenv.cfg" && -x "$venv/bin/python" ]] || { echo "Incomplete virtual environment at $venv" >&2; exit 1; }
"$venv/bin/python" -I -c 'import sys; assert sys.prefix != sys.base_prefix and sys.version_info[:2] == (3, 13)'
uv pip install --python "$venv/bin/python" -r share/axon/pyproject.toml
uv pip install --python "$venv/bin/python" --no-deps --group share/axon/pyproject.toml:pyrefly
if [[ "${AXON_TORCH:-cpu}" == cpu ]]; then
    uv pip install --python "$venv/bin/python" 'torch>=2.5' --index-url https://download.pytorch.org/whl/cpu
fi
