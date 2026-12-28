"""Installed only for a Run & track cell. Never store tensors in telemetry."""

import math
import sys
import time

MIME = "application/vnd.axon.live+json"


def scalar(x):
    torch = sys.modules.get("torch")
    numpy = sys.modules.get("numpy")
    if torch and type(x) in (torch.Tensor, torch.nn.Parameter):
        if x.numel() != 1 or x.is_complex():
            return None
        x = x.detach().item()
    elif numpy and isinstance(x, (numpy.floating, numpy.integer)):
        x = float(x)
    if type(x) not in (int, float):
        return None
    return float(x) if math.isfinite(x) else ("NaN" if math.isnan(x) else "Inf")


class Recorder:
    def __init__(self, ip, manual):
        self.ip = ip
        self.mode = None
        self.step = 0
        self.pending = []
        self.sent = 0
        self.alert = None
        self.manual = manual
        self.before = self.signature()
        if not manual:
            try:
                import torch
            except ImportError:
                return

            class Loss(torch.overrides.TorchFunctionMode):
                def __torch_function__(_, func, types, args=(), kwargs=None):
                    if func is torch.Tensor.backward or func is torch.autograd.backward:
                        roots = args[0] if args else (kwargs or {}).get("tensors")
                        if isinstance(roots, (list, tuple)):
                            roots = roots[0] if len(roots) == 1 else None
                        self.observe(roots)
                    return func(*args, **(kwargs or {}))

            self.mode = Loss()
            self.mode.__enter__()

    def signature(self):
        ns = self.ip.user_ns
        return {name: id(ns.get(name)) for name in ("loss", "train_loss", "val_loss")}

    def observe(self, target=None):
        # The optional observer must not turn an unsupported tensor into a failed run.
        try:
            ns = self.ip.user_ns
            current = self.signature()
            val = (
                ns.get("val_loss")
                if current["val_loss"] != self.before["val_loss"]
                else None
            )
            if target is None and not self.step:
                for name in ("train_loss", "loss"):
                    if current[name] != self.before[name]:
                        target = ns.get(name)
                        break
            loss = scalar(target)
            if loss is not None or val is not None:
                self.record(
                    loss,
                    scalar(val),
                    self.step + int(loss is not None) or 1,
                    ns.get("epoch"),
                    ns.get("total_steps"),
                    None,
                )
                self.before = current
        except Exception:
            pass

    def log(
        self,
        loss,
        val_loss=None,
        *,
        step=None,
        epoch=None,
        total_steps=None,
        wait_ms=None,
    ):
        """Log one step. Use explicit one-based steps for sparse sampling."""
        if step is None:
            step = self.step + 1
        if type(step) is not int or not self.step < step <= 2**53:
            raise ValueError("step must be a positive, increasing integer")
        train, valid = scalar(loss), scalar(val_loss)
        if train is None or (val_loss is not None and valid is None):
            raise ValueError("Use real scalar losses")
        self.record(train, valid, step, epoch, total_steps, wait_ms)

    def record(self, train, val, step, epoch, total, wait):
        self.step = step
        sample = dict(step=step, train=train, val=val)
        for name, value in (("epoch", epoch), ("total", total)):
            if type(value) is int and 0 <= value <= 2**53:
                sample[name] = value
        if type(wait) in (int, float) and 0 <= wait < 1e12:
            sample["wait_ms"] = wait
        first_bad = False
        for name in ("train", "val"):
            if not self.alert and isinstance(sample[name], str):
                self.alert = [step, name, sample[name]]
                first_bad = True
        self.pending.append(sample)
        if len(self.pending) > 128:
            # Keep endpoints and prefer sparse validation samples over their neighbours.
            middle = self.pending[1:-1]
            self.pending = (
                [self.pending[0]]
                + [
                    b if b["val"] is not None else a
                    for a, b in zip(middle[::2], middle[1::2])
                ]
                + self.pending[-2:]
            )
        now = time.monotonic()
        if first_bad or now - self.sent >= 0.2:
            self.flush()
            self.sent = now

    def flush(self):
        if self.pending:
            self.ip.display_pub.publish(
                data={MIME: dict(points=self.pending, alert=self.alert)}
            )
            self.pending = []

    def finish(self):
        if self.mode is not None:
            self.mode.__exit__(None, None, None)
            self.mode = None
        if not self.manual:
            self.observe()
        self.flush()


active = None


def start(ip, manual):
    if "axon_live" in sys.modules:
        raise ValueError("axon_live is already loaded in this kernel")
    global active
    active = Recorder(ip, manual)
    sys.modules["axon_live"] = ip._axon_live


def log(*args, **kwargs):
    if active is None:
        raise RuntimeError("Use Live training → Run & track to record losses")
    active.log(*args, **kwargs)


def stop():
    global active
    try:
        assert active is not None
        active.finish()
    finally:
        active = None
        sys.modules.pop("axon_live", None)
