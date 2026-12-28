"""One-shot local tooling for a notebook-wide virtual Python module."""

import ast
import json
import subprocess
import sys


def analyze(q):
    cells, which, action = q["cells"], q["index"], q["action"]
    src = "\n\n".join(cells)
    starts = [1]
    for c in cells:
        starts.append(starts[-1] + c.count("\n") + 2)

    def locate(line):
        i = max(j for j, start in enumerate(starts[:-1]) if start <= line)
        return (i, line - starts[i] + 1)

    if action in ("Format", "Diagnostics"):
        args = (
            ["format", "-"]
            if action == "Format"
            else ["check", "--output-format", "json", "-"]
        )
        p = subprocess.run(
            [sys.executable, "-I", "-m", "ruff", *args, "--isolated"],
            input=cells[which] if action == "Format" else src,
            capture_output=True,
            text=True,
            timeout=8,
            creationflags=subprocess.CREATE_NO_WINDOW if sys.platform == "win32" else 0,
        )
        if action == "Format":
            if p.returncode:
                raise ValueError(p.stderr)
            return {"text": p.stdout.rstrip("\n")}
        out = []
        for e in json.loads(p.stdout):
            i, line = locate(e["location"]["row"])
            out.append(
                {
                    "index": i,
                    "label": f"Cell {i + 1} · {line}    {e['code']}   {e['message']}",
                }
            )
        return {"issues": out}
    if action == "Run dependents":
        known = set()
        selected = []
        for i in range(which, len(cells)):
            try:
                tree = ast.parse(cells[i])
            except SyntaxError:
                continue
            loads = {
                n.id
                for n in ast.walk(tree)
                if isinstance(n, ast.Name) and isinstance(n.ctx, ast.Load)
            }
            if i == which or loads & known:
                selected.append(i)
                known.update(
                    n.id
                    for n in ast.walk(tree)
                    if isinstance(n, ast.Name) and isinstance(n.ctx, ast.Store)
                )
                known.update(
                    n.name
                    for n in ast.walk(tree)
                    if isinstance(n, (ast.ClassDef, ast.FunctionDef))
                )
        return {"indices": selected}
    import jedi

    script = jedi.Script(src)
    line = starts[which] + q["line"]
    col = q["col"]
    targets = script.goto(line, col)
    if (
        action == "Definition"
        and targets
        and targets[0].line
        and targets[0].module_path is None
    ):
        return {"index": locate(targets[0].line)[0]}
    docs = [d.to_string() for d in script.get_signatures(line, col)]
    docs.extend(d.docstring()[:600] for d in script.infer(line, col)[:2])
    return {"info": "\n".join(docs) or "No matching definition in this notebook"}


if __name__ == "__main__":
    try:
        print(json.dumps(analyze(json.load(sys.stdin))))
    except Exception as exc:
        print(json.dumps({"info": str(exc)}))
