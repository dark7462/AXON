import base64
import io
import json
import subprocess
import sys
from pathlib import Path

import nbformat
from PIL import Image

root = Path(__file__).parents[2]


def tool(name, request):
    return json.loads(
        subprocess.check_output(
            [sys.executable, "-I", str(root / "python" / (name + ".py"))],
            input=json.dumps(request).encode(),
        )
    )


def test_notebooks():
    for path in (root / "examples").glob("*.ipynb"):
        nbformat.validate(nbformat.read(path, as_version=4))


def test_language():
    def query(action, last):
        return tool(
            "language",
            {
                "action": action,
                "cells": ["x = 2", "", "y = x + 1", last],
                "index": 3,
                "line": 0,
                "col": 1,
            },
        )

    assert query("Format", "x=2")["text"] == "x = 2"
    assert query("Diagnostics", "print(unknown)")["issues"][0]["index"] == 3
    assert query("Definition", "x + y")["index"] == 0
    assert tool(
        "language",
        {
            "action": "Run dependents",
            "cells": ["x=1", "y=x+1", "z=0", "print(y)"],
            "index": 0,
        },
    )["indices"] == [0, 1, 3]


def test_math():
    items = [
        r"x^2",
        r"\frac{a}{b}",
        r"\begin{bmatrix}1&2\\3&4\end{bmatrix}",
        r"\begin{align}\sum\limits_{i=0}^n i &= x \tag{4}\\ y &= \frac{1}{m}\end{align}",
        r"\begin{aligned}a &= b\\[4pt] c &= d\end{aligned}",
        r"\boxed{\frac{1}{\text{batch\_size}}}",
    ]
    images = tool("math_render", items)
    assert set(images) == set(items)
    assert all(v.startswith("iVBOR") for v in images.values())


def test_equation_layout():
    fraction = r"\frac{1}{x_i}"
    block = f"$${fraction}$$"
    matrix = r"$$\begin{matrix}1&22\\333&4\end{matrix}$$"
    brackets = matrix.replace("matrix", "bmatrix")
    parens = matrix.replace("matrix", "pmatrix")
    product = brackets.replace("$$\\begin", "$$W = \\begin").replace("}$$", "}x$$")
    items = [fraction, block, matrix, brackets, parens, product]
    invalid = [r"\input{bad}", r"\begin{bmatrix}1\end{pmatrix}", "x" * 1025]
    images = tool("math_render", items + invalid)
    assert set(images) == set(items)

    def alpha(expr):
        return Image.open(io.BytesIO(base64.b64decode(images[expr]))).getchannel("A")

    assert alpha(block).height > alpha(fraction).height
    assert alpha(block).getextrema() == (0, 255)
    assert alpha(matrix).width < alpha(brackets).width < alpha(product).width
    assert alpha(brackets).tobytes() != alpha(parens).tobytes()


def test_notebook_completion_worker(tmp_path):
    # Supply only static project / environment sources. Neither the interpreter
    # nor any analyzed code may run while completing an identifier.
    marker = tmp_path / "executed"
    trap = f"open({str(marker)!r}, 'w').close()"
    windows = sys.platform == "win32"
    python = tmp_path / ".venv" / ("Scripts/python.exe" if windows else "bin/python")
    python.parent.mkdir(parents=True)
    python.write_text(f"#!/bin/sh\ntouch {marker}\n")
    python.chmod(0o755)
    site = python.parent.parent / (
        "Lib/site-packages" if windows else "lib/python3.13/site-packages"
    )
    site.mkdir(parents=True)
    (site / "sample_ml.py").write_text(f"{trap}\ndef predict_batch(x): pass\n")
    (tmp_path / "training.py").write_text(f"{trap}\nloss_history = []\n")

    with subprocess.Popen(
        [sys.executable, "-I", str(root / "python/pyrefly_server.py")],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    ) as proc:

        def query(current, col=None):
            lines = current.split("\n")
            request = {
                "action": "Complete",
                "cells": [
                    trap,
                    "import training\nimport sample_ml as ml\nvalues = []",
                    current,
                ],
                "line": len(lines) - 1,
                "col": len(lines[-1]) if col is None else col,
                "root": str(tmp_path),
                "python": str(python),
            }
            proc.stdin.write(json.dumps(request) + "\n")
            proc.stdin.flush()
            result = json.loads(proc.stdout.readline())
            return {item["label"]: item for item in result["items"]}

        assert "values" in query("valu")
        assert "append" in query("values.")
        assert "predict_batch" in query("ml.pred")
        assert "loss_history" in query("training.los")
        assert "sample_ml" in query("import sample_")
        assert "print" in query("pri")
        edit = query("x = 1\n'🔥'; values.apx", 14)["append"]["textEdit"]
        assert edit == {
            "newText": "append",
            "range": {
                "start": {"line": 1, "character": 12},
                "end": {"line": 1, "character": 15},
            },
        }
        assert not query("# pri")
        assert not query('text = "pri')
        assert not marker.exists()


def test_pyrefly_inference_across_cells(tmp_path):
    def request(current, col, action="Hover"):
        return json.dumps(
            {
                "action": action,
                "root": str(tmp_path),
                "python": sys.executable,
                "cells": [
                    "import torch\nimport numpy as np",
                    "features = torch.randn(32, 128)\nweights = torch.randn(128, 10)",
                    current,
                ],
                "line": 0,
                "col": col,
            }
        )

    requests = [
        request("logits = features @ weights", 1),
        request("batch = np.zeros((4, 8))", 1),
        request("scores = [0.1, 0.2]", 2),
        request("torch.nn.Lin", 12, "Complete"),
        request("logits = features @ torch.ones(128, 64)", 2),
    ]
    responses = subprocess.check_output(
        [sys.executable, "-I", str(root / "python/pyrefly_server.py")],
        text=True,
        input="\n".join(requests) + "\n",
        timeout=30,
    )
    first, array, types, menu, changed = map(json.loads, responses.splitlines())
    assert "Tensor[[32, 10]]" in first["hover"]
    assert "ndarray[[4, 8]" in array["hover"]
    assert "list[float]" in types["hover"]
    assert "Linear" in {entry["label"] for entry in menu["items"]}
    assert "Tensor[[32, 64]]" in changed["hover"]


def test_shape_hints_and_errors(tmp_path):
    def check(width):
        return tool(
            "pyrefly_server",
            dict(
                action="Shapes",
                root=str(tmp_path),
                python=sys.executable,
                line=0,
                col=0,
                cells=[
                    "import torch\nx = torch.randn(32, 128)\nbad = x @ x",
                    f"w = torch.randn({width}, 10)\n'🚀'; logits = x @ w",
                ],
            ),
        )

    bad = check(64)
    assert len(bad["diagnostics"]) == 1
    assert bad["diagnostics"][0]["range"]["start"] == dict(line=1, character=14)
    assert "128" in bad["diagnostics"][0]["message"]
    good = check(128)
    assert good["diagnostics"] == []
    assert any(
        h["label"] == "[32, 10]" and h["position"]["line"] == 1 for h in good["hints"]
    )


def test_linear_error_omits_unknown_dimensions(tmp_path):
    result = tool(
        "pyrefly_server",
        dict(
            action="Shapes",
            root=str(tmp_path),
            python=sys.executable,
            line=0,
            col=0,
            cells=[
                "import torch\nimport numpy as np",
                "m=torch.nn.Linear(128,10)\nx=torch.randn(16,64)\ny=m(x)\na=np.zeros((3,4))",
            ],
        ),
    )
    assert "128" in result["diagnostics"][0]["message"]
    assert all("tuple" not in h["label"] for h in result["hints"])
    assert any(h["label"] == "[3, 4]" for h in result["hints"])


def test_pyrefly_closed_reader():
    with subprocess.Popen(
        [sys.executable, "-I", "-u", str(root / "python/pyrefly_server.py")],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    ) as proc:
        assert proc.stdout and proc.stdin and proc.stderr
        proc.stdout.close()
        proc.stdin.write("{}\n")
        proc.stdin.close()
        assert proc.wait(timeout=20) == 0, proc.stderr.read()
        assert "Traceback" not in proc.stderr.read()


def test_signature_help(tmp_path):
    def request(line):
        before, after = line.split("|")
        return json.dumps(
            {
                "action": "Signature",
                "root": str(tmp_path),
                "python": sys.executable,
                "cells": [
                    "def scale(x: int, factor: int = 2) -> int: return x * factor",
                    before + after,
                ],
                "line": before.count("\n"),
                "col": len(before.split("\n")[-1]),
            }
        )

    lines = [
        "scale(|",
        "scale(1,|)",
        "scale(\n  1,\n  |)",
        "scale(factor=2, x=|)",
        'scale("🙂", |)',
        "scale(scale(1, 2), |)",
        "scale(1, 2)|",
        "# scale(|",
        '"scale(|"',
        "scale(1, len(|))",
        "import torch\ntorch.nn.Linear(32, |)",
    ]
    data = "\n".join(map(request, lines)) + "\n"
    output = subprocess.check_output(
        [sys.executable, "-I", str(root / "python/pyrefly_server.py")],
        input=data,
        text=True,
        timeout=30,
    )
    hints = [json.loads(line)["signature"] for line in output.splitlines()]

    def active(hint):
        return hint["label"].encode()[hint["start"] : hint["end"]].decode()

    assert "-> int" in hints[0]["label"]
    assert [active(h) for h in hints[:6]] == [
        "x: int",
        "factor: int = 2",
        "factor: int = 2",
        "x: int",
        "factor: int = 2",
        "factor: int = 2",
    ]
    assert hints[6:9] == [None] * 3
    assert active(hints[9]).startswith("obj:")
    assert hints[10]["label"].startswith("Linear(in_features:")
    assert active(hints[10]).startswith("out_features:")


def test_pyrefly_windows_scripts_fallback(tmp_path, monkeypatch):
    import runpy
    import sysconfig

    find = runpy.run_path(str(root / "python/pyrefly_server.py"))["find_pyrefly"]
    tools = tmp_path / "tools"
    python = tmp_path / "python.exe"
    scripts = tmp_path / "Scripts"
    scripts.mkdir()
    name = "pyrefly.exe"
    (scripts / name).touch()
    monkeypatch.setattr(
        sysconfig, "get_path", lambda key: {"scripts": str(scripts)}[key]
    )
    assert find(tools, python, name) == scripts / name
    (tmp_path / name).touch()
    assert find(tools, python, name) == tmp_path / name
    (tools / "bin").mkdir(parents=True)
    (tools / "bin" / name).touch()
    assert find(tools, python, name) == tools / "bin" / name


def test_pyrefly_windows_watchdog():
    # Exercise the hard exit in a disposable helper, never in pytest.
    script = """
import runpy, sys, threading
server = runpy.run_path(sys.argv[1])["Server"]()
finished = threading.Event()
if sys.argv[2] == "recovered":
    finished.set()
server.expire(finished, grace=0.01)
assert server.expired
"""
    for state, expected in [("recovered", 0), ("stuck", 1)]:
        result = subprocess.run(
            [
                sys.executable,
                "-I",
                "-c",
                script,
                str(root / "python/pyrefly_server.py"),
                state,
            ],
            capture_output=True,
            timeout=10,
        )
        assert result.returncode == expected and not result.stderr, result.stderr
