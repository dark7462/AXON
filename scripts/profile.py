"""Time a release window independently of kernel execution."""

import json
import os
import re
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

import psutil

with tempfile.TemporaryDirectory() as tmp:
    for count in (1, 1200):
        path = Path(tmp) / f"{count}.ipynb"
        path.write_text(
            json.dumps(
                {
                    "nbformat": 4,
                    "nbformat_minor": 5,
                    "metadata": {},
                    "cells": [
                        {
                            "id": f"c{i}",
                            "source": f"x = {i}\nprint(x)",
                            "cell_type": "code",
                            "metadata": {},
                            "outputs": [],
                            "execution_count": None,
                        }
                        for i in range(count)
                    ],
                }
            )
        )
        with subprocess.Popen(
            ["target/release/axon", str(path)],
            env=dict(os.environ, AXON_HOME=tmp, AXON_SMOKE_SECONDS="9"),
            stderr=subprocess.PIPE,
            text=True,
        ) as p:
            proc = psutil.Process(p.pid)
            time.sleep(3)
            proc.cpu_percent()
            cpu = proc.cpu_percent(interval=4)
            rss = proc.memory_info().rss
            children = proc.children(recursive=True)
            pss = 0
            helpers = []
            for process in [proc, *children]:
                try:
                    pss += getattr(process.memory_full_info(), "pss", 0)
                    if process != proc:
                        helpers.append(process.name())
                except psutil.NoSuchProcess:
                    continue
            total = f", tree {pss / 1e6:.1f} MB PSS" if pss else ""
            stderr = p.communicate(timeout=12)[1]
            if p.returncode:
                raise RuntimeError(stderr)
            print(
                f"{count} cells: {stderr.strip().splitlines()[-1]}, "
                f"idle {rss / 1e6:.1f} MB RSS{total}, {cpu:.1f}% CPU, helpers {helpers}",
                flush=True,
            )
    for mode, frames in [("direct", 120), ("wheel", 600)]:
        print(f"{mode} scroll, {frames} frames per run", flush=True)
        rates = []
        misses = 0
        for _ in range(3):
            result = subprocess.run(
                ["target/release/axon", str(path)],
                env=dict(
                    os.environ,
                    AXON_HOME=tmp,
                    AXON_PROFILE_SCROLL=mode,
                    AXON_SCROLL_FRAMES=str(frames),
                ),
                stderr=subprocess.PIPE,
                text=True,
                timeout=60,
                check=True,
            )
            print(result.stderr.strip(), flush=True)
            match = re.search(
                r"(\d+) scroll callbacks in ([\d.]+)s, end item (\d+)", result.stderr
            )
            late = re.search(r"over 16.67 ms (\d+)/(\d+)", result.stderr)
            if not match or not late or int(late[2]) != frames:
                raise RuntimeError("Missing scroll timings")
            # The two-line fixture advances roughly one row per two input events.
            if int(match[3]) < frames * 0.45:
                raise RuntimeError("Scroll events did not advance the notebook")
            rates.append(int(match[1]) / float(match[2]))
            misses += int(late[1])
        print(
            f"Median {mode} rate {statistics.median(rates):.1f} callbacks/s, "
            f"{misses}/{frames * len(rates)} intervals over 16.67 ms",
            flush=True,
        )
