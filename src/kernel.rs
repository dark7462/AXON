use anyhow::{Context, Result};
use async_channel::{Receiver, Sender, bounded};
use serde_json::{Value as V, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
};

pub fn bridge_python() -> PathBuf {
    if let Some(path) = std::env::var_os("AXON_PYTHON") {
        return path.into();
    }
    let exe = std::env::current_exe().unwrap_or_default();
    if let Some(bin) = exe.parent() {
        if bin.ends_with("target/debug") || bin.ends_with("target/release") {
            let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".venv/bin/python");
            if dev.is_file() {
                return dev;
            }
        }
        if let Some(prefix) = bin.parent() {
            let venv = prefix.join("share/axon/venv/bin/python");
            if venv.is_file() {
                return venv;
            }
        }
    }
    "python3".into()
}

pub fn worker(dir: &Path, tx: Sender<V>, rx: Receiver<V>) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let file = tmp.path().join("bridge.py");
    std::fs::write(&file, include_str!("../python/bridge.py"))?;
    std::fs::write(
        tmp.path().join("lens.py"),
        include_str!("../python/lens.py"),
    )?;
    std::fs::write(
        tmp.path().join("plots.py"),
        include_str!("../python/plots.py"),
    )?;
    std::fs::write(
        tmp.path().join("training.py"),
        include_str!("../python/training.py"),
    )?;
    std::fs::write(
        tmp.path().join("experiments.py"),
        include_str!("../python/experiments.py"),
    )?;
    std::fs::write(tmp.path().join("ml.py"), include_str!("../python/ml.py"))?;
    std::fs::write(
        tmp.path().join("live.py"),
        include_str!("../python/live.py"),
    )?;
    std::fs::write(
        tmp.path().join("live_kernel.py"),
        include_str!("../python/live_kernel.py"),
    )?;
    let mut child = Command::new(bridge_python())
        .args(["-I", "-u"])
        .arg(file)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("Run scripts/setup.sh or set AXON_PYTHON")?;
    let mut stdin = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    thread::spawn(move || {
        while let Ok(value) = rx.recv_blocking() {
            if writeln!(stdin, "{value}").is_err() {
                break;
            }
        }
    });
    let mut reader = BufReader::new(output);
    let result = (|| -> Result<()> {
        loop {
            let mut line = Vec::new();
            if reader
                .by_ref()
                .take(64 * 1024 * 1024)
                .read_until(b'\n', &mut line)?
                == 0
            {
                break;
            }
            anyhow::ensure!(line.last() == Some(&b'\n'), "Message exceeded 64 MiB");
            let msg: V = serde_json::from_slice(&line)?;
            anyhow::ensure!(
                msg["v"] == 1 && msg["event"].is_string(),
                "Invalid bridge response"
            );
            if tx.send_blocking(msg).is_err() {
                break;
            }
        }
        Ok(())
    })();
    drop(reader);
    let status = child.wait()?;
    result?;
    anyhow::ensure!(
        status.success(),
        "Bridge exited with {status}. Check AXON_PYTHON, jupyter_client and ipykernel."
    );
    Ok(())
}
pub fn launch(dir: PathBuf) -> (Sender<V>, Receiver<V>) {
    let (send, rx) = bounded(64);
    let (tx, inbox) = bounded(128);
    thread::spawn(move || {
        if let Err(e) = worker(&dir, tx.clone(), rx) {
            let _ = tx.send_blocking(json!({"event":"crash","message":format!("{e:#}")}));
        }
    });
    (send, inbox)
}
