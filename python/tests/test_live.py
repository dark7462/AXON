import json
import sys
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).parents[1]))
import live  # noqa: E402
import live_kernel  # noqa: E402


def test_bounded_sparse_history_and_stall(tmp_path):
    run = live.Run({"live_dir": str(tmp_path)}, lambda *args, **kwargs: None)
    ip = SimpleNamespace(
        user_ns={},
        display_pub=SimpleNamespace(
            publish=lambda data: run.ingest(data[live_kernel.MIME])
        ),
    )
    recorder = live_kernel.Recorder(ip, True)
    for i in range(1, 5001):
        recorder.log(1 / i, 2 / i if i == 1200 else None)
        if i % 300 == 0:
            recorder.flush()
    recorder.finish()
    run.progress -= 61
    run.tick()
    assert run.data["status"] == "Stalled"
    run.ingest({"points": [{"step": 5001, "train": 0.2}]})
    run.sent = -1
    run.tick()
    assert run.data["status"] == "Running"
    run.tick("Completed")
    points = run.data["points"]
    assert len(points) <= 1024 and points[0]["step"] == 1 and points[-1]["step"] == 5001
    assert any(p.get("val") == 2 / 1200 for p in points)
    assert all(a["step"] < b["step"] for a, b in zip(points, points[1:]))


def test_untrusted_display_data_and_disabled_history(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    run = live.Run({}, lambda *args, **kwargs: None)
    run.ingest(
        {
            "points": [
                {},
                None,
                {"step": True},
                {"step": 1, "train": float("inf"), "val": {"bad": 1}, "file": "unsafe"},
            ],
            "alert": [1, {}, []],
        }
    )
    run.tick("Completed")
    assert run.data["points"] == [{"step": 1}]
    assert "alert" not in run.data
    json.dumps(run.data, allow_nan=False)
    assert not list(tmp_path.iterdir())
