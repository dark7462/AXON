//! Preserve the JSON representation of untouched cells, including multi-line strings.
use anyhow::{Result, bail, ensure};
use serde_json::{Value as V, json};
use std::{collections::HashSet, fs, io::Write, path::Path, sync::Arc};
use tempfile::NamedTempFile;
use uuid::Uuid;

#[cfg(windows)]
mod windows;

pub fn lines(v: &V) -> String {
    match v {
        V::String(s) => s.clone(),
        V::Array(a) => a.iter().filter_map(V::as_str).collect(),
        _ => String::new(),
    }
}
fn id() -> String {
    Uuid::new_v4().simple().to_string()
}
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub key: String,
    pub data: Arc<V>,
}
impl Cell {
    pub fn new(kind: &str, source: &str) -> Self {
        let mut data = json!({"cell_type":kind,"metadata":{},"source":source});
        if kind == "code" {
            data["outputs"] = json!([]);
            data["execution_count"] = V::Null;
        }
        Self {
            key: id(),
            data: Arc::new(data),
        }
    }
    pub fn copy(&self) -> Self {
        Self {
            key: id(),
            data: self.data.clone(),
        }
    }
    pub fn edit(&mut self) -> &mut V {
        Arc::make_mut(&mut self.data)
    }
    pub fn source(&self) -> String {
        lines(&self.data["source"])
    }
    pub fn kind(&self) -> &str {
        self.data["cell_type"].as_str().unwrap_or("raw")
    }
    pub fn set(&mut self, s: &str) {
        if self.source() != s {
            let v = if self.data["source"].is_array() {
                json!(s.split_inclusive('\n').collect::<Vec<_>>())
            } else {
                json!(s)
            };
            self.edit()["source"] = v;
        }
    }
    pub fn convert(&mut self, kind: &str) {
        if self.kind() == kind {
            return;
        }
        let data = self.edit().as_object_mut().unwrap();
        data.insert("cell_type".into(), json!(kind));
        if kind == "code" {
            data.insert("outputs".into(), json!([]));
            data.insert("execution_count".into(), V::Null);
        } else {
            data.shift_remove("outputs");
            data.shift_remove("execution_count");
        }
    }
    pub fn heading(&self) -> Option<(usize, String)> {
        if self.kind() != "markdown" {
            return None;
        }
        let s = self.source();
        let first = s.trim_start().lines().next()?;
        let n = first.bytes().take_while(|b| *b == b'#').count();
        ((1..=6).contains(&n) && first[n..].starts_with(' '))
            .then(|| (n, first[n..].trim().to_string()))
    }
    pub fn outputs(&self) -> &[V] {
        self.data["outputs"].as_array().map_or(&[], Vec::as_slice)
    }
    pub fn clear(&mut self) {
        if self.kind() == "code" {
            self.edit()["outputs"] = json!([]);
            self.edit()["execution_count"] = V::Null;
        }
    }
    pub fn output(&mut self, mut o: V) {
        if self.kind() != "code" {
            return;
        }
        let a = self.edit()["outputs"].as_array_mut().unwrap();
        if let Some(last) = a.last_mut()
            && o["output_type"] == "stream"
            && last["output_type"] == "stream"
            && o["name"] == last["name"]
        {
            if let V::String(s) = &mut last["text"] {
                s.push_str(&lines(&o["text"]));
            } else {
                let s = lines(&last["text"]) + &lines(&o["text"]);
                last["text"] = V::String(s);
            }
            return;
        }
        if let Some(obj) = o.as_object_mut() {
            obj.shift_remove("transient");
        }
        a.push(o)
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Book {
    root: Arc<V>,
    pub cells: Vec<Cell>,
    indent: usize,
    newline: bool,
}
impl Default for Book {
    fn default() -> Self {
        Self {
            root: Arc::new(
                json!({"metadata":{"kernelspec":{"name":"python3","display_name":"Python 3","language":"python"}},"nbformat":4,"nbformat_minor":5,"cells":[]}),
            ),
            cells: vec![Cell::new("code", "")],
            indent: 1,
            newline: true,
        }
    }
}
impl Book {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut root: V = serde_json::from_slice(bytes)?;
        ensure!(
            root["nbformat"] == 4
                && root["metadata"].is_object()
                && root["nbformat_minor"].is_u64(),
            "Expected nbformat 4 metadata"
        );
        let mut cells = Vec::new();
        let mut ids = HashSet::new();
        for mut value in std::mem::take(
            root["cells"]
                .as_array_mut()
                .ok_or_else(|| anyhow::anyhow!("Missing cells"))?,
        ) {
            let src = &value["source"];
            ensure!(
                value["cell_type"].is_string()
                    && value["metadata"].is_object()
                    && (src.is_string()
                        || src.as_array().is_some_and(|a| a.iter().all(V::is_string))),
                "Malformed cell {}",
                cells.len() + 1
            );
            ensure!(
                value["cell_type"] != "code" || value["outputs"].is_array(),
                "Malformed code output list"
            );
            let mut key = value["id"].as_str().map(str::to_owned).unwrap_or_else(id);
            if !ids.insert(key.clone()) {
                key = id();
            }
            if root["nbformat_minor"].as_u64().unwrap() >= 5 {
                value["id"] = json!(key)
            }
            cells.push(Cell {
                key,
                data: Arc::new(value),
            });
        }
        let indent = bytes
            .split(|b| *b == b'\n')
            .nth(1)
            .map_or(0, |s| s.iter().take_while(|b| **b == b' ').count().min(8));
        Ok(Self {
            cells,
            root: Arc::new(root),
            indent,
            newline: bytes.ends_with(b"\n"),
        })
    }
    pub fn encode(&self, strip: bool) -> Result<Vec<u8>> {
        let mut root = (*self.root).clone();
        let has_id = root["nbformat_minor"].as_u64().unwrap_or(0) >= 5;
        root["cells"] = V::Array(
            self.cells
                .iter()
                .map(|c| {
                    let mut v = (*c.data).clone();
                    if has_id || v.get("id").is_some() {
                        v["id"] = json!(c.key)
                    }
                    if strip && c.kind() == "code" {
                        v["outputs"] = json!([]);
                        v["execution_count"] = V::Null
                    }
                    v
                })
                .collect(),
        );
        let mut bytes = if self.indent == 0 {
            serde_json::to_vec(&root)?
        } else {
            use serde::Serialize;
            let mut buf = Vec::new();
            let spaces = vec![b' '; self.indent];
            root.serialize(&mut serde_json::Serializer::with_formatter(
                &mut buf,
                serde_json::ser::PrettyFormatter::with_indent(&spaces),
            ))?;
            buf
        };
        if self.newline {
            bytes.push(b'\n')
        }
        Ok(bytes)
    }
    pub fn visible(&self, collapsed: &HashSet<String>) -> Vec<usize> {
        let mut depth = 7;
        let mut result = Vec::new();
        for (i, c) in self.cells.iter().enumerate() {
            if let Some((n, _)) = c.heading()
                && n <= depth
            {
                depth = 7;
                if collapsed.contains(&c.key) {
                    depth = n
                }
            } else if depth != 7 {
                continue;
            }
            result.push(i)
        }
        result
    }
    pub fn script(&self) -> String {
        self.cells
            .iter()
            .map(|c| {
                if c.kind() == "code" {
                    format!("# %%\n{}\n\n", c.source())
                } else {
                    format!(
                        "# %% [{}]\n# {}\n\n",
                        c.kind(),
                        c.source().replace('\n', "\n# ")
                    )
                }
            })
            .collect()
    }
}
/// Compare against the bytes originally read before replacing a file in the same directory.
pub fn atomic(path: &Path, bytes: &[u8], expected: Option<&[u8]>) -> Result<()> {
    write_file(path, bytes, expected, false)
}
/// Save As and exports must never replace a concurrently created destination.
pub fn create_new(path: &Path, bytes: &[u8]) -> Result<()> {
    write_file(path, bytes, None, true)
}
fn write_file(path: &Path, bytes: &[u8], expected: Option<&[u8]>, exclusive: bool) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    // A lock on the destination inode would be lost when it is replaced.
    // Lock the directory itself, including aliases: an open directory on Unix
    // and a named mutex keyed to the directory's file ID on Windows.
    #[cfg(unix)]
    let directory = {
        let directory = fs::File::open(parent)?;
        directory.lock()?;
        directory
    };
    #[cfg(windows)]
    let _directory = windows::lock_directory(parent)?;
    if let Ok(meta) = fs::symlink_metadata(path) {
        ensure!(
            meta.is_file(),
            "Refusing to replace a symlink or special file"
        );
        file.as_file().set_permissions(meta.permissions())?;
    }
    file.as_file().sync_all()?;
    #[cfg(test)]
    tests::interrupt_at(path, "prepared");
    if let Some(old) = expected {
        let disk = fs::read(path)?;
        if disk != old {
            bail!("File changed on disk. Compare with disk or use Save As.")
        }
        if bytes == old {
            return Ok(());
        }
    }
    #[cfg(unix)]
    {
        if exclusive {
            file.persist_noclobber(path)?;
        } else {
            file.persist(path)?;
        }
        #[cfg(test)]
        tests::interrupt_at(path, "replaced");
        directory.sync_all()?;
    }
    #[cfg(windows)]
    {
        windows::persist(file, path, exclusive)?;
        #[cfg(test)]
        tests::interrupt_at(path, "replaced");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    // Exit without running destructors, only in the dedicated test subprocess.
    pub(super) fn interrupt_at(path: &Path, phase: &str) {
        if std::env::var("AXON_TEST_CRASH").as_deref() == Ok(phase)
            && std::env::var_os("AXON_TEST_DIR")
                .is_some_and(|d| path == Path::new(&d).join("work.ipynb"))
        {
            std::process::exit(77);
        }
    }

    fn writer(dir: &Path, name: &str) -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "tests::save_worker"])
            .env("AXON_TEST_DIR", dir)
            .env("AXON_TEST_EDIT", name)
            .stdout(Stdio::null());
        cmd
    }

    #[test]
    fn save_worker() -> Result<()> {
        let Ok(edit) = std::env::var("AXON_TEST_EDIT") else {
            return Ok(());
        };
        let dir = std::path::PathBuf::from(std::env::var_os("AXON_TEST_DIR").unwrap());
        let old = fs::read(dir.join("original"))?;
        let mut book = Book::parse(&old)?;
        book.cells[0].set(&edit);
        let bytes = book.encode(false)?;
        create_new(&dir.join(&edit), &bytes)?;
        interrupt_at(&dir.join("work.ipynb"), "snapshot");
        if let Err(e) = atomic(&dir.join("work.ipynb"), &bytes, Some(&old)) {
            assert!(e.to_string().contains("File changed on disk"));
            std::process::exit(78);
        }
        interrupt_at(&dir.join("work.ipynb"), "committed");
        fs::remove_file(dir.join(edit))?;
        Ok(())
    }

    #[test]
    fn concurrent_writers_and_interrupted_saves() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let path = dir.join("work.ipynb");
        let old = Book::default().encode(false)?;
        fs::write(dir.join("original"), &old)?;
        let source =
            |p: &Path| -> Result<String> { Ok(Book::parse(&fs::read(p)?)?.cells[0].source()) };
        for (phase, expected) in [
            ("snapshot", ""),
            ("prepared", ""),
            ("replaced", "replaced"),
            ("committed", "committed"),
        ] {
            fs::write(&path, &old)?;
            let status = writer(dir, phase).env("AXON_TEST_CRASH", phase).status()?;
            assert_eq!(status.code(), Some(77));
            assert_eq!(source(&path)?, expected);
            let recovery = dir.join(phase);
            assert_eq!(source(&recovery)?, phase);
            if phase == "replaced" {
                // Model a filesystem replay that loses the unsynced rename.
                // The separately committed recovery must still restore this edit.
                fs::write(&path, &old)?;
                atomic(&path, &fs::read(&recovery)?, Some(&old))?;
                assert_eq!(source(&path)?, phase);
                assert_eq!(source(&recovery)?, phase);
            }
        }
        fs::write(&path, &old)?;
        let mut a = writer(dir, "left").spawn()?;
        #[cfg(windows)]
        let b_dir = {
            // A differently cased path reaches the same directory but must
            // share its save mutex.
            let text = dir.to_string_lossy();
            std::path::PathBuf::from(text.to_uppercase())
        };
        #[cfg(not(windows))]
        let b_dir = dir.to_path_buf();
        let mut b = writer(&b_dir, "right").spawn()?;
        let (saved, conflict) = match (a.wait()?.code(), b.wait()?.code()) {
            (Some(0), Some(78)) => ("left", "right"),
            (Some(78), Some(0)) => ("right", "left"),
            other => panic!("expected one conflict, got {other:?}"),
        };
        assert_eq!(source(&path)?, saved);
        assert_eq!(source(&dir.join(conflict))?, conflict);
        assert!(!dir.join(saved).exists());
        Ok(())
    }
    #[cfg(windows)]
    #[test]
    fn lock_worker() -> Result<()> {
        let Some(dir) = std::env::var_os("AXON_TEST_LOCK_DIR") else {
            return Ok(());
        };
        let dir = std::path::PathBuf::from(dir);
        fs::write(dir.join("ready"), b"")?;
        let _guard = windows::lock_directory(&dir)?;
        fs::write(dir.join("acquired"), b"")?;
        Ok(())
    }
    #[cfg(windows)]
    #[test]
    fn directory_lock_blocks_other_process_through_alias() -> Result<()> {
        use std::time::{Duration, Instant};
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let alias = std::path::PathBuf::from(dir.to_string_lossy().to_uppercase());
        let guard = windows::lock_directory(dir)?;
        let mut child = Command::new(std::env::current_exe()?)
            .args(["--exact", "tests::lock_worker"])
            .env("AXON_TEST_LOCK_DIR", &alias)
            .stdout(Stdio::null())
            .spawn()?;
        let wait_until = |deadline: Instant, child: &mut std::process::Child| -> Result<()> {
            while Instant::now() < deadline {
                if let Some(status) = child.try_wait()? {
                    anyhow::bail!("lock worker exited while the directory lock was held: {status}");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(())
        };
        let ready = dir.join("ready");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready.exists() {
            if let Some(status) = child.try_wait()? {
                anyhow::bail!("lock worker exited before attempting the lock: {status}");
            }
            if Instant::now() >= deadline {
                child.kill()?;
                anyhow::bail!("timed out waiting for the lock worker to start");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if let Err(error) = wait_until(Instant::now() + Duration::from_millis(500), &mut child) {
            child.kill()?;
            return Err(error);
        }
        if dir.join("acquired").exists() {
            child.kill()?;
            anyhow::bail!("lock worker acquired the directory lock while it was held");
        }
        drop(guard);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait()? {
                anyhow::ensure!(status.success(), "lock worker failed: {status}");
                break;
            }
            if Instant::now() >= deadline {
                child.kill()?;
                anyhow::bail!("timed out waiting for the directory lock to be released");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        anyhow::ensure!(
            dir.join("acquired").exists(),
            "lock worker did not acquire the lock"
        );
        windows::lock_directory(&alias)?;
        Ok(())
    }
    #[cfg(windows)]
    #[test]
    fn atomic_supports_extended_paths() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut dir = tmp.path().to_path_buf();
        for i in 0..5 {
            dir.push(format!(
                "segment_{i:02}_abcdefghijklmnopqrstuvwxyz0123456789"
            ));
        }
        assert!(dir.as_os_str().len() > 260);
        fs::create_dir_all(&dir)?;
        let path = dir.join("work.ipynb");
        atomic(&path, b"first", None)?;
        assert_eq!(fs::read(&path)?, b"first");
        atomic(&path, b"second", Some(b"first"))?;
        assert_eq!(fs::read(&path)?, b"second");
        assert!(create_new(&path, b"third").is_err());
        assert_eq!(fs::read(&path)?, b"second");
        assert_eq!(fs::read_dir(&dir)?.count(), 1, "temporary file left behind");
        Ok(())
    }
    #[test]
    fn roundtrip() -> Result<()> {
        let v = json!({"cells":[{"id":"k","cell_type":"code","metadata":{"tags":["foo"]},"source":["π\n","🐍"],"execution_count":4,"outputs":[{"output_type":"display_data","data":{"image/png":"AAAA","x/test":"opaque"},"metadata":{}}],"custom":123},{"id":"p","cell_type":"markdown","source":"hi","attachments":{"a":{}},"metadata":{}}],"metadata":{"a":1},"extension":true,"nbformat":4,"nbformat_minor":5});
        let mut b = Book::parse(&serde_json::to_vec(&v)?)?;
        assert_eq!(serde_json::from_slice::<V>(&b.encode(false)?)?, v);
        b.cells[0].set("x\ny");
        let mut want = v;
        want["cells"][0]["source"] = json!(["x\n", "y"]);
        assert_eq!(serde_json::from_slice::<V>(&b.encode(false)?)?, want);
        assert!(Book::parse(&b.encode(true)?)?.cells[0].outputs().is_empty());
        Ok(())
    }
    #[test]
    fn folds() {
        let b = Book {
            cells: ["# A", "a", "## B", "### C", "# D", "end"]
                .map(|s| Cell::new("markdown", s))
                .to_vec(),
            ..Book::default()
        };
        assert_eq!(
            b.visible(&HashSet::from([b.cells[0].key.clone()])),
            [0, 4, 5]
        );
    }
    #[test]
    fn malformed_empty_large() {
        for bad in ["null", "{", "{}"] {
            assert!(Book::parse(bad.as_bytes()).is_err())
        }
        let mut b = Book::default();
        b.cells.clear();
        assert!(
            Book::parse(&b.encode(false).unwrap())
                .unwrap()
                .cells
                .is_empty()
        );
        b.cells = (0..1200).map(|_| Cell::new("code", "print(2)")).collect();
        b.cells[200]
            .output(json!({"output_type":"stream","name":"stdout","text":"z".repeat(1_000_000)}));
        let bytes = b.encode(false).unwrap();
        let start = std::time::Instant::now();
        let parsed = Book::parse(&bytes).unwrap();
        eprintln!("1200 cells + 1 MB output parsed in {:?}", start.elapsed());
        assert_eq!(parsed.encode(false).unwrap(), bytes)
    }
    #[test]
    fn conflict() -> Result<()> {
        let d = tempfile::tempdir()?;
        let p = d.path().join("x");
        create_new(&p, b"one")?;
        assert!(create_new(&p, b"other").is_err());
        assert!(atomic(&p, b"two", Some(b"zero")).is_err());
        assert_eq!(fs::read(p)?, b"one");
        Ok(())
    }
}
