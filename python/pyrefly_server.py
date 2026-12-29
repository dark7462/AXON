"""Persistent Pyrefly LSP session for one AXON window. No notebook execution."""

import errno
import io
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import sysconfig
import tempfile
import threading
import tokenize
from pathlib import Path

# Arch bundles private tools beside the app. Other installations use the
# bridge venv so the selected kernel never needs to have Pyrefly installed.
TOOLS = (
    Path(sys.argv[1]) if len(sys.argv) > 1 else Path(sys.prefix) / "lib/axon/pyrefly"
)
NAME = "pyrefly.exe" if os.name == "nt" else "pyrefly"
BUNDLED = (TOOLS / "bin" / NAME).is_file()


def find_pyrefly(tools, executable, name):
    for candidate in (tools / "bin" / name, executable.with_name(name)):
        if candidate.is_file():
            return candidate
    # A base Windows installation puts console scripts in Scripts, while
    # virtual environments normally put them next to python.exe.
    return Path(sysconfig.get_path("scripts")) / name


PYREFLY = find_pyrefly(TOOLS, Path(sys.executable), NAME)
STUBS = TOOLS if BUNDLED else Path(sysconfig.get_path("purelib"))

KINDS = {
    2: "method",
    3: "function",
    5: "field",
    6: "variable",
    7: "class",
    9: "module",
    10: "property",
    14: "keyword",
    21: "constant",
    22: "struct",
}


def in_literal(source, position):
    try:
        for token in tokenize.generate_tokens(io.StringIO(source).readline):
            if token.start >= position:
                break
            if token.type == tokenize.COMMENT and token.end >= position:
                return True
            if token.type == tokenize.STRING and token.end > position:
                return True
            if token.type == tokenize.ERRORTOKEN and token.string in ("'", '"'):
                return token.start[0] == position[0]
    except tokenize.TokenError as exc:
        return "multi-line string" in exc.args[0]
    except IndentationError:
        pass
    return False


def call_name(source, position):
    # Pyrefly may still return the previous call when the caret has passed ')'.
    calls = []
    name = ""
    try:
        for token in tokenize.generate_tokens(io.StringIO(source).readline):
            if token.start >= position:
                break
            if token.type == tokenize.COMMENT and token.end >= position:
                return None
            if token.type == tokenize.OP:
                if token.string == "(":
                    calls.append(name)
                elif token.string == ")" and calls:
                    calls.pop()
            name = token.string if token.type == tokenize.NAME else ""
    except (tokenize.TokenError, IndentationError):
        # Incomplete statements are normal while typing.
        pass
    return calls[-1] if calls else None


def signature_help(result, callable_name):
    signatures = (result or {}).get("signatures", [])
    if not signatures:
        return {"signature": None}
    index = result.get("activeSignature") or 0
    sig = signatures[index if 0 <= index < len(signatures) else 0]
    label = sig["label"].removesuffix(": ...")
    active = sig.get("activeParameter", result.get("activeParameter"))
    start = end = 0
    cursor = label.find("(") + 1
    for i, param in enumerate(sig.get("parameters", [])):
        name = param["label"]
        if isinstance(name, list):
            # LSP label offsets count UTF-16 code units.
            encoded = label.encode("utf-16-le")
            left, right = (len(encoded[: n * 2].decode("utf-16-le")) for n in name)
        else:
            left = label.find(name, cursor)
            if left < 0:
                continue
            right = left + len(name)
        # Pyrefly includes the receiver in some labels but omits it from
        # the actual parameter list for bound methods and constructors.
        if (
            i == 0
            and isinstance(name, str)
            and label[cursor:left].startswith(("self:", "cls:"))
            and label[cursor:left].rstrip().endswith(",")
        ):
            label = label[:cursor] + label[left:]
            right -= left - cursor
            left = cursor
        if i == active:
            start, end = left, right
            break
        cursor = right
    if label.startswith("(") and callable_name:
        label = callable_name + label
        start += len(callable_name)
        end += len(callable_name)
    return {
        "signature": {
            "label": label,
            "start": len(label[:start].encode()),
            "end": len(label[:end].encode()),
        }
    }


def suggestions(result, current, row, col):
    # Pyrefly relies on the editor to filter the list. GPUI's edit ranges
    # count Unicode characters within the cell, not UTF-16 units in the module.
    start = col
    while start and (current[start - 1].isalnum() or current[start - 1] == "_"):
        start -= 1
    end = col
    while end < len(current) and (current[end].isalnum() or current[end] == "_"):
        end += 1
    prefix = current[start:col]
    matches = []
    seen = set()
    for entry in result.get("items", []) if isinstance(result, dict) else result or []:
        name = entry["label"]
        if (
            not name.casefold().startswith(prefix.casefold())
            or name in seen
            or name == current[start:end]
            or entry.get("additionalTextEdits")
            or not name.rstrip("=").isidentifier()
        ):
            continue
        seen.add(name)
        matches.append(entry)
    matches.sort(
        key=lambda e: (
            e["label"].startswith("_"),
            not e["label"].startswith(prefix),
            e.get("sortText", e["label"]),
        )
    )
    items = []
    for entry in matches[:150]:
        name = entry["label"]
        item = {
            "label": name,
            "filterText": prefix,
            "kind": entry.get("kind"),
            "detail": KINDS.get(entry.get("kind")),
            "textEdit": {
                "range": {
                    "start": {"line": row, "character": start},
                    "end": {"line": row, "character": end},
                },
                "newText": name,
            },
        }
        items.append(item)
    return {"items": items}


def configure(folder, root, directory, python):
    # Keep project build hooks and interpreters out of analysis. The virtual
    # document lives in a private config root and is only sent over stdio.
    exe = Path(python or sys.executable)
    sites = []
    if exe.is_absolute() and os.name == "nt":
        prefix = (
            exe.parent.parent if exe.parent.name.lower() == "scripts" else exe.parent
        )
        site = prefix / "Lib" / "site-packages"
        if site.is_dir():
            sites = [site]
    elif exe.is_absolute():
        sites = sorted(
            p
            for p in (exe.parent.parent / "lib").glob("python*/site-packages")
            if p.is_dir()
        )
    bridge = Path(sysconfig.get_path("purelib"))
    if not sites:
        sites = [bridge]
    stubs = folder / "stubs"
    stubs.mkdir()
    for name in ("torch-shape-stubs", "numpy-shape-stubs", "shape_extensions"):
        source = STUBS / name
        if source.is_dir():
            if os.name == "nt":
                shutil.copytree(source, stubs / name)
            else:
                (stubs / name).symlink_to(source, target_is_directory=True)
    version = re.fullmatch(r"python(\d+\.\d+)", sites[0].parent.name)
    config = {
        "skip-interpreter-query": True,
        "python-version": version[1]
        if version
        else f"{sys.version_info.major}.{sys.version_info.minor}",
        "site-package-path": [str(stubs), *map(str, sites)],
        "search-path": list(dict.fromkeys([str(folder), directory, root])),
        "disable-search-path-heuristics": True,
    }
    (folder / "pyrefly.toml").write_text(
        "".join(
            f"{key} = {json.dumps(value, ensure_ascii=False)}\n"
            for key, value in config.items()
        ),
        encoding="utf-8",
    )


class Server:
    expired = False

    def expire(self, finished, grace=2):
        self.expired = True
        proc = self.proc
        if proc is not None:
            try:
                proc.kill()
            except OSError:
                pass
        # A stuck setup or inherited pipe can outlive the LSP process.
        # EOF tells the Rust client to discard this helper and start a fresh one.
        if not finished.wait(grace):
            os._exit(1)

    def __init__(self):
        self.proc = None
        self.folder = None
        self.config = None
        self.source = None
        self.serial = 0

    def close(self):
        if self.proc is not None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=1)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()
            self.proc = None
        if self.folder is not None:
            self.folder.cleanup()
            self.folder = None
        self.source = None

    def start(self, config):
        if self.config == config and self.proc and self.proc.poll() is None:
            return
        self.close()
        self.config = config
        self.folder = tempfile.TemporaryDirectory(prefix="axon-pyrefly-")
        folder = Path(self.folder.name)
        configure(folder, *config)
        self.uri = (folder / "notebook.py").as_uri()
        if not PYREFLY.is_file():
            raise RuntimeError("Pyrefly is missing. Run AXON's setup script.")
        self.proc = subprocess.Popen(
            [str(PYREFLY), "lsp", "--indexing-mode", "none", "-j", "2"],
            cwd=folder,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            creationflags=subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0,
        )
        if self.expired:
            raise TimeoutError("Pyrefly timed out")
        self.call(
            "initialize",
            {
                "processId": os.getpid(),
                "rootUri": folder.as_uri(),
                "workspaceFolders": [{"uri": folder.as_uri(), "name": "AXON"}],
                "capabilities": {
                    "textDocument": {
                        "hover": {"contentFormat": ["markdown"]},
                        "completion": {"completionItem": {"snippetSupport": False}},
                    }
                },
            },
        )
        self.send(method="initialized", params={})

    def send(self, **fields):
        data = json.dumps({"jsonrpc": "2.0", **fields}, ensure_ascii=False).encode()
        assert self.proc and self.proc.stdin
        self.proc.stdin.write(f"Content-Length: {len(data)}\r\n\r\n".encode() + data)
        self.proc.stdin.flush()

    def call(self, method, params):
        self.serial += 1
        self.send(id=self.serial, method=method, params=params)
        assert self.proc and self.proc.stdout
        reader = self.proc.stdout
        while True:
            length = None
            while True:
                line = reader.readline()
                if not line:
                    raise RuntimeError("Pyrefly stopped unexpectedly")
                if not line.strip():
                    break
                if line.lower().startswith(b"content-length:"):
                    length = int(line.split(b":", 1)[1])
            if length is None:
                raise RuntimeError("Invalid Pyrefly response")
            message = json.loads(reader.read(length))
            if "method" in message:
                if "id" in message:
                    self.send(id=message["id"], result=None)
                continue
            if message.get("id") == self.serial:
                if "error" in message:
                    raise RuntimeError(message["error"]["message"])
                return message["result"]

    def shapes(self, cells):
        # LSP uses UTF-16 in the virtual module. GPUI counts characters per cell.
        base = sum(c.count("\n") + 2 for c in cells[:-1])
        lines = cells[-1].split("\n")

        def local(pos):
            i = pos["line"] - base
            if not 0 <= i < len(lines):
                return None
            prefix = lines[i].encode("utf-16-le")[: 2 * pos["character"]]
            return {"line": i, "character": len(prefix.decode("utf-16-le", "ignore"))}

        doc = {"textDocument": {"uri": self.uri}}
        span = {
            "start": {"line": base, "character": 0},
            "end": {
                "line": base + len(lines) - 1,
                "character": len(lines[-1].encode("utf-16-le")) // 2,
            },
        }
        hints = []
        for item in self.call("textDocument/inlayHint", {**doc, "range": span}) or []:
            pos = local(item["position"])
            label = item["label"]
            if isinstance(label, list):
                label = "".join(part["value"] for part in label)
            match = re.search(r"(?:Tensor|ndarray)\[(\[[^\[\]]*\])", label)
            if pos and match:
                hints.append(
                    dict(position=pos, label=match[1], paddingLeft=True, kind=1)
                )
        errors = []
        for issue in self.call("textDocument/diagnostic", doc)["items"]:
            message = issue["message"]
            if not re.search(
                r"shape|conflicting extents|dimension mismatch|Tensor\[\[|ndarray\[\[",
                message,
                re.I,
            ):
                continue
            start, end = (local(issue["range"][key]) for key in ("start", "end"))
            if start and end:
                errors.append(
                    dict(
                        range=dict(start=start, end=end),
                        source="Pyrefly",
                        severity=issue.get("severity", 1),
                        message=message,
                    )
                )
        return dict(hints=hints[:256], diagnostics=errors[:100])

    def analyze(self, q):
        if q["action"] == "Warm":
            self.start((q["root"], q.get("directory", q["root"]), q["python"]))
            return {"ready": True}
        cells = q["cells"]
        row, col = q["line"], q["col"]
        current = cells[-1].split("\n")[row]
        hover = q["action"] == "Hover"
        signature = q["action"] == "Signature"
        callable_name = call_name(cells[-1], (row + 1, col)) if signature else None
        if signature and callable_name is None:
            return {"signature": None}
        if q["action"] == "Complete" and in_literal(cells[-1], (row + 1, col)):
            return {"items": []}
        self.start((q["root"], q.get("directory", q["root"]), q["python"]))
        source = "\n\n".join(cells)
        if self.source != source:
            doc = {"uri": self.uri, "version": self.serial}
            if self.source is None:
                self.send(
                    method="textDocument/didOpen",
                    params={
                        "textDocument": {**doc, "languageId": "python", "text": source}
                    },
                )
            else:
                self.send(
                    method="textDocument/didChange",
                    params={"textDocument": doc, "contentChanges": [{"text": source}]},
                )
            self.source = source
        if q["action"] == "Shapes":
            return self.shapes(cells)
        position = {
            "line": row + sum(c.count("\n") + 2 for c in cells[:-1]),
            "character": len(current[:col].encode("utf-16-le")) // 2,
        }
        if signature:
            return signature_help(
                self.call(
                    "textDocument/signatureHelp",
                    {"textDocument": {"uri": self.uri}, "position": position},
                ),
                callable_name,
            )
        method = "textDocument/hover" if hover else "textDocument/completion"
        result = self.call(
            method, {"textDocument": {"uri": self.uri}, "position": position}
        )
        if not hover:
            return suggestions(result, current, row, col)
        # Only show Pyrefly's type signature, without virtual file links.
        value = result["contents"]["value"] if result else ""
        return {
            "hover": value.split("```", 2)[1].removeprefix("python\n").strip()
            if value.startswith("```")
            else value.split("\n")[0]
        }


def timed_out(*_):
    raise TimeoutError("Pyrefly timed out")


if __name__ == "__main__":
    server = Server()
    if sys.platform != "win32":
        signal.signal(signal.SIGALRM, timed_out)
    try:
        for request in sys.stdin:
            if sys.platform == "win32":
                finished = threading.Event()
                timer = threading.Timer(15, server.expire, args=(finished,))
                server.expired = False
                timer.start()
            else:
                signal.alarm(15)
            try:
                answer = server.analyze(json.loads(request))
            except Exception as exc:
                server.close()
                answer = {"info": str(exc)}
            finally:
                if sys.platform == "win32":
                    finished.set()
                    timer.cancel()
                    timer.join()
                    if server.expired:
                        server.close()
                        answer = {"info": "Pyrefly timed out"}
                else:
                    signal.alarm(0)
            try:
                print(json.dumps(answer), flush=True)
            except OSError as exc:
                # The window can disappear during analysis. Still close the LSP
                # in finally, and avoid a second flush on interpreter shutdown.
                if not isinstance(exc, BrokenPipeError) and not (
                    os.name == "nt" and exc.errno == errno.EINVAL
                ):
                    raise
                with open(os.devnull, "w") as sink:
                    os.dup2(sink.fileno(), sys.stdout.fileno())
                break
    finally:
        server.close()
