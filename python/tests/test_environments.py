import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).parents[1] / "environments.py"
BIN = "Scripts" if os.name == "nt" else "bin"
PYTHON = "python.exe" if os.name == "nt" else "python"


def venv_python(root):
    return root / BIN / PYTHON


def call(root, action, value="", python=sys.executable, uv=True):
    return json.loads(
        subprocess.check_output(
            [sys.executable, "-X", "utf8", "-I", str(SCRIPT)],
            cwd=root,
            input=json.dumps(
                dict(action=action, python=str(python), value=value, uv=uv),
                ensure_ascii=False,
            ).encode(),
        )
    )


def test_read_only_discovery(tmp_path):
    root = tmp_path / "café"
    root.mkdir()
    fake = venv_python(root / ".venv")
    fake.parent.mkdir(parents=True)
    fake.write_text("#!/bin/sh\ntouch leaked\n")
    fake.chmod(0o755)
    assert str(fake) in call(root, "scan")["choices"]
    assert not (root / "leaked").exists()
    assert not call(root, "check")["writable"]
    assert "error" in call(root, "install", "numpy")
    assert "error" in call(root, "create", "../unsafe")
    assert "error" in call(root, "create", ".venv")
    assert fake.read_text().startswith("#!/bin/sh")


@pytest.mark.parametrize("use_uv", [True, False])
def test_venv(tmp_path, use_uv):
    if use_uv and not shutil.which("uv"):
        pytest.skip("uv unavailable")
    python = venv_python(tmp_path / ".venv")
    command = (
        ["uv", "venv", "--no-project", "--python", sys.executable]
        if use_uv
        else [sys.executable, "-I", "-m", "venv", "--without-pip"]
    )
    subprocess.run([*command, str(python.parent.parent)], check=True, cwd=tmp_path)
    info = call(tmp_path, "check", python=python)
    assert info["writable"]
    assert info["choices"][str(python)] == ("uv" if use_uv else "venv")
    assert "error" in call(tmp_path, "install", "--system", python)
    assert "error" in call(tmp_path, "remove", "pip; exit", python)
    assert os.path.samefile(info["prefix"], python.parent.parent)
