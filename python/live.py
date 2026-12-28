"""Bridge-owned hardware samples and bounded, local training summaries."""

import json
import os
import subprocess
import tempfile
import threading
import time
import uuid
from pathlib import Path

import psutil


def gpu():
    # Device-wide readings, independent of the selected kernel and its CUDA state.
    for card in sorted(Path("/sys/class/drm").glob("card[0-9]*/device")):
        try:
            busy = int((card / "gpu_busy_percent").read_text())
            used = int((card / "mem_info_vram_used").read_text())
            total = int((card / "mem_info_vram_total").read_text())
            return dict(gpu=busy, vram=used, capacity=total)
        except (OSError, ValueError):
            continue
    if os.name == "nt":
        paths = [
            Path(os.environ["SystemRoot"]) / "System32/nvidia-smi.exe",
            Path(os.environ["ProgramFiles"])
            / "NVIDIA Corporation/NVSMI/nvidia-smi.exe",
        ]
    else:
        paths = [Path("/usr/bin/nvidia-smi"), Path("/usr/local/bin/nvidia-smi")]
    for path in paths:
        if path.is_file():
            result = subprocess.check_output(
                [
                    path,
                    "--id=0",
                    "--query-gpu=utilization.gpu,memory.used,memory.total",
                    "--format=csv,noheader,nounits",
                ],
                timeout=1,
                stderr=subprocess.DEVNULL,
                creationflags=subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0,
            )
            busy, used, total = map(int, result.split(b","))
            return dict(gpu=busy, vram=used << 20, capacity=total << 20)
    return {}


class Run:
    def __init__(self, m, emit):
        self.emit = emit
        self.start = self.progress = time.monotonic()
        self.sent = -1
        self.dirty = True
        self.folder = Path(m["live_dir"]) if m.get("live_dir") else None
        self.stopped = threading.Event()
        self.hardware = {}
        self.data: dict = dict(
            id=f"{time.time_ns()}-{uuid.uuid4().hex}",
            cell=m.get("cell", 0),
            stamp=time.strftime("%b %d · %H:%M:%S"),
            points=[],
            status="Running",
        )
        threading.Thread(target=self.sample, daemon=True).start()

    def sample(self):
        while not self.stopped.is_set():
            hw = {}
            try:
                hw["cpu"] = psutil.cpu_percent(interval=0.1)
                ram = psutil.virtual_memory()
                hw.update(ram=ram.total - ram.available, memory=ram.total)
                hw.update(gpu())
            except (OSError, ValueError, subprocess.SubprocessError, psutil.Error):
                pass
            self.hardware = hw
            self.stopped.wait(0.9)

    def ingest(self, batch):
        # Treat the entire display payload as untrusted, including step numbers.
        if not isinstance(batch, dict) or not isinstance(batch.get("points"), list):
            return
        points = self.data["points"]
        for item in batch["points"][:128]:
            if not isinstance(item, dict):
                continue
            step = item.get("step")
            if (
                type(step) is not int
                or not 0 < step <= 2**53
                or (points and step < points[-1]["step"])
            ):
                continue
            point = {"step": step}
            for key in ("train", "val"):
                x = item.get(key)
                if type(x) in (int, float) and -1e308 <= x <= 1e308:
                    point[key] = x
            for key in ("epoch", "total"):
                x = item.get(key)
                if type(x) is int and 0 <= x <= 2**53:
                    self.data[key] = x
            wait = item.get("wait_ms")
            if type(wait) in (float, int) and 0 <= wait < 1e12:
                self.data["wait_ms"] = wait
            if points and step == points[-1]["step"]:
                points[-1].update(point)
            else:
                points.append(point)
            if len(points) > 1024:
                # Thin old pairs only, preserving the first step and sparse validation.
                points[1:769] = [
                    b if "val" in b else a
                    for a, b in zip(points[1:769:2], points[2:769:2])
                ]
            self.progress = time.monotonic()
            self.dirty = True
        alert = batch.get("alert")
        if (
            isinstance(alert, list)
            and len(alert) == 3
            and type(alert[0]) is int
            and 0 < alert[0] <= 2**53
            and alert[1] in ("train", "val")
            and alert[2] in ("NaN", "Inf")
        ):
            self.data.setdefault(
                "alert",
                f"{'Training' if alert[1] == 'train' else 'Validation'} loss is {alert[2]} at step {alert[0]}",
            )

    def tick(self, status=None):
        now = time.monotonic()
        if status:
            self.stopped.set()
        elif now - self.sent < (0.25 if self.dirty else 1):
            return
        self.dirty = False
        self.sent = now
        self.data.update(
            status=status or ("Stalled" if now - self.progress >= 60 else "Running"),
            seconds=round(now - self.start, 2),
            updated=int(time.time()),
            hardware=self.hardware,
        )
        if self.folder:
            try:
                self.folder.mkdir(mode=0o700, parents=True, exist_ok=True)
                with tempfile.NamedTemporaryFile(
                    dir=self.folder, mode="w", delete=False
                ) as f:
                    try:
                        json.dump(self.data, f, allow_nan=False)
                        f.close()
                        os.replace(f.name, self.folder / (self.data["id"] + ".json"))
                    finally:
                        Path(f.name).unlink(missing_ok=True)
            except OSError:
                self.folder = None
                self.data["save_error"] = True
        self.emit("live", run=self.data)
