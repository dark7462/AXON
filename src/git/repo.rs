//! Git plumbing runs on a worker. Paths stay literal, including non-UTF-8
//! names, and revision arguments are obtained from Git, never a shell.
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
};

const LIMIT: u64 = 8 * 1024 * 1024;

fn run(dir: &Path, args: &[&str], paths: &[&Path]) -> Result<Vec<u8>> {
    let mut git = crate::kernel::background_command("git");
    git.current_dir(dir)
        .args([
            "--no-pager",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "color.ui=false",
        ])
        .args(args)
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("LC_ALL", "C")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if !paths.is_empty() {
        git.arg("--").args(paths);
    }
    let mut child = git
        .spawn()
        .context("Cannot start Git. Check that git is on PATH")?;
    let stderr = child.stderr.take().unwrap();
    let mut output = Vec::new();
    let (read, errors) = std::thread::scope(|scope| {
        let errors = scope.spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr.take(65536).read_to_end(&mut buf);
            buf
        });
        let read = child
            .stdout
            .take()
            .unwrap()
            .take(LIMIT + 1)
            .read_to_end(&mut output);
        (read, errors.join().unwrap_or_default())
    });
    let status = child.wait()?;
    read?;
    ensure!(
        output.len() as u64 <= LIMIT,
        "Git output exceeds 8 MiB. Narrow the selection."
    );
    if !status.success() && !(args.contains(&"--no-index") && status.code() == Some(1)) {
        let err = String::from_utf8_lossy(&errors);
        let msg = err
            .trim()
            .lines()
            .take(3)
            .filter(|line| !line.contains("://"))
            .collect::<Vec<_>>()
            .join(" ");
        if msg.is_empty() {
            bail!("Git command failed. Check repository configuration and credentials.");
        }
        bail!("{}", msg.chars().take(400).collect::<String>())
    }
    Ok(output)
}

fn text(root: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&run(root, args, &[])?)
        .trim_end()
        .to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: PathBuf,
    pub old: Option<PathBuf>,
    pub index: char,
    index_oid: Vec<u8>,
    pub work: char,
    pub conflict: bool,
}
impl Change {
    pub fn paths(&self, staged: bool) -> Vec<&Path> {
        let mut paths = vec![self.path.as_path()];
        if (if staged { self.index } else { self.work }) == 'R'
            && let Some(old) = &self.old
        {
            paths.push(old);
        }
        paths
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    pub remote: bool,
    pub upstream: Option<(String, String)>,
}

impl Branch {
    pub fn reference(&self) -> String {
        format!(
            "refs/{}/{}",
            if self.remote { "remotes" } else { "heads" },
            self.name
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub id: String,
    pub subject: String,
    pub author: String,
    pub age: String,
    pub labels: String,
    pub lane: usize,
    pub edges: Vec<(usize, usize)>,
    pub incoming: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub root: PathBuf,
    pub head: String,
    pub branch: String,
    pub upstream: String,
    pub ahead: usize,
    pub behind: usize,
    pub changes: Vec<Change>,
    pub branches: Vec<Branch>,
    pub commits: Vec<Commit>,
    pub more: bool,
    pub remotes: Vec<String>,
}
impl Snapshot {
    pub fn title(&self) -> &str {
        if self.branch == "(detached)" {
            self.head.get(..8).unwrap_or("Detached")
        } else {
            &self.branch
        }
    }
    pub fn tracking(&self) -> Option<&(String, String)> {
        self.branches
            .iter()
            .find(|b| !b.remote && b.name == self.branch)?
            .upstream
            .as_ref()
    }
    pub fn staged(&self) -> usize {
        self.changes.iter().filter(|c| c.index != '.').count()
    }
    pub fn unstaged(&self) -> usize {
        self.changes.iter().filter(|c| c.work != '.').count()
    }
}

// The status bar reads HEAD without scanning files, filters or history.
pub fn branch_label(dir: &Path) -> Option<String> {
    if !dir.ancestors().any(|p| p.join(".git").exists()) {
        return None;
    }
    text(dir, &["symbolic-ref", "--short", "-q", "HEAD"])
        .or_else(|_| text(dir, &["rev-parse", "--short", "HEAD"]))
        .ok()
}

fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    #[cfg(unix)]
    {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        Ok(PathBuf::from(OsStr::from_bytes(bytes)))
    }
    #[cfg(windows)]
    {
        Ok(PathBuf::from(
            std::str::from_utf8(bytes).context("Git path is not valid UTF-8")?,
        ))
    }
}

fn status(root: &Path) -> Result<Snapshot> {
    let bytes = run(
        root,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=all",
        ],
        &[],
    )?;
    let mut fields = bytes.split(|b| *b == 0);
    let mut s = Snapshot {
        root: root.to_owned(),
        ..Default::default()
    };
    while let Some(field) = fields.next() {
        let Some(&kind) = field.first() else { continue };
        if kind == b'#' {
            let header = String::from_utf8_lossy(field);
            if let Some((key, value)) = header.split_once(' ').and_then(|(_, v)| v.split_once(' '))
            {
                match key {
                    "branch.head" => s.branch = value.into(),
                    "branch.oid" => s.head = value.into(),
                    "branch.upstream" => s.upstream = value.into(),
                    "branch.ab" => {
                        if let Some((a, b)) = value.split_once(' ') {
                            s.ahead = a.trim_start_matches('+').parse()?;
                            s.behind = b.trim_start_matches('-').parse()?;
                        }
                    }
                    _ => {}
                }
            }
            continue;
        }
        let count = match kind {
            b'1' => 9,
            b'2' => 10,
            b'u' => 11,
            b'?' => 2,
            _ => continue,
        };
        let path = field
            .splitn(count, |b| *b == b' ')
            .nth(count - 1)
            .context("Invalid Git status")?;
        let old = if kind == b'2' {
            Some(path_from_bytes(
                fields.next().context("Missing rename source")?,
            )?)
        } else {
            None
        };
        let (index, work) = match kind {
            b'?' => ('.', '?'),
            b'u' => ('.', 'U'),
            _ => (field[2] as char, field[3] as char),
        };
        s.changes.push(Change {
            path: path_from_bytes(path)?,
            old,
            index,
            index_oid: if index == '.' {
                vec![]
            } else {
                field
                    .split(|b| *b == b' ')
                    .nth(7)
                    .context("Missing index object")?
                    .to_vec()
            },
            work,
            conflict: kind == b'u',
        });
    }
    Ok(s)
}

// Each lane waits for a parent commit. Continue the first parent in its
// child's lane, fork for new merge parents and join already pending parents.
fn history(
    root: &Path,
    scope: Option<&str>,
    limit: usize,
    head: bool,
) -> Result<(Vec<Commit>, bool)> {
    let count = format!("-{}", limit + 1);
    let mut args = vec![
        "log",
        "--topo-order",
        "--decorate=short",
        "--no-show-signature",
        "-z",
        "--format=%H%x1f%P%x1f%an%x1f%ar%x1f%D%x1f%s",
        &count,
    ];
    if let Some(reference) = scope {
        args.push(reference);
    } else {
        args.extend(["--branches", "--remotes", "--tags"]);
        if head {
            args.push("HEAD");
        }
    }
    args.push("--");
    let bytes = run(root, &args, &[])?;
    let mut lanes: Vec<String> = vec![];
    let mut rows = vec![];
    for record in bytes.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        if rows.len() == limit {
            return Ok((rows, true));
        }
        let data = String::from_utf8_lossy(record);
        let parts = data.splitn(6, '\x1f').collect::<Vec<_>>();
        let [id, parents, author, age, labels, subject] = parts.as_slice() else {
            continue;
        };
        let lane = lanes.iter().position(|p| p == id).unwrap_or(lanes.len());
        let incoming = lane < lanes.len();
        let mut after = lanes.clone();
        if incoming {
            after.remove(lane);
        }
        let mut next = lane;
        for parent in parents.split_whitespace() {
            if !after.iter().any(|p| p == parent) {
                after.insert(next, parent.to_owned());
                next += 1;
            }
        }
        let mut edges = vec![];
        for (to, target) in after.iter().enumerate() {
            if let Some(from) = lanes.iter().position(|p| p == target) {
                edges.push((from, to));
            }
            if parents.split_whitespace().any(|p| p == target) {
                edges.push((lane, to));
            }
        }
        lanes = after;
        rows.push(Commit {
            id: id.to_string(),
            author: author.to_string(),
            age: age.to_string(),
            labels: labels.to_string(),
            subject: subject.to_string(),
            lane,
            edges,
            incoming,
        });
    }
    Ok((rows, false))
}

pub fn inspect(dir: &Path, scope: Option<&str>, limit: usize) -> Result<Option<Snapshot>> {
    let raw = match run(dir, &["rev-parse", "--show-toplevel"], &[]) {
        Ok(data) => data,
        Err(err) if err.to_string().contains("not a git repository") => return Ok(None),
        Err(err) => return Err(err),
    };
    let root = path_from_bytes(raw.strip_suffix(b"\n").unwrap_or(&raw))?;
    let mut s = status(&root)?;
    s.remotes = text(&root, &["remote"])?
        .lines()
        .map(str::to_owned)
        .collect();
    let refs = text(
        &root,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)%09%(upstream:remotename)%09%(upstream:remoteref)%09%(symref)%09.",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    for line in refs.lines() {
        let fields = line.split('\t').collect::<Vec<_>>();
        let [reference, remote, target, "", _] = fields.as_slice() else {
            continue;
        };
        let Some(name) = reference
            .strip_prefix("refs/heads/")
            .or_else(|| reference.strip_prefix("refs/remotes/"))
        else {
            continue;
        };
        s.branches.push(Branch {
            name: name.into(),
            remote: reference.starts_with("refs/remotes/"),
            upstream: (!remote.is_empty() && !target.is_empty())
                .then(|| (remote.to_string(), target.to_string())),
        });
    }
    let scope = scope.filter(|r| s.branches.iter().any(|b| b.reference() == *r));
    (s.commits, s.more) = history(&root, scope, limit, s.head != "(initial)")?;
    Ok(Some(s))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Review {
    File(Change, bool),
    Commit(String),
    Compare(Branch),
}
impl Review {
    pub fn patch(&self, root: &Path) -> Result<String> {
        let flags = [
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--unified=4",
        ];
        let data = match self {
            Self::Compare(b) => {
                let mut args = vec!["diff", "--stat", "--patch"];
                args.extend(flags);
                let reference = b.reference();
                args.extend(["HEAD", &reference, "--"]);
                run(root, &args, &[])?
            }
            Self::Commit(id) => {
                let mut args = vec![
                    "show",
                    "--format=%s%n%an  ·  %ai%n%n%b",
                    "--stat",
                    "--patch",
                    "--first-parent",
                ];
                args.extend(flags);
                args.extend([id, "--"]);
                run(root, &args, &[])?
            }
            Self::File(c, staged) => {
                let mut args = vec!["diff"];
                args.extend(flags);
                if *staged {
                    args.push("--cached");
                }
                if c.work == '?' && !staged {
                    args.push("--no-index");
                    let meta = std::fs::symlink_metadata(root.join(&c.path))?;
                    ensure!(
                        meta.is_file() || meta.is_symlink(),
                        "Open the nested repository separately"
                    );
                    run(root, &args, &[Path::new("/dev/null"), &c.path])?
                } else {
                    run(root, &args, &c.paths(*staged))?
                }
            }
        };
        Ok(String::from_utf8_lossy(&data).into_owned())
    }
}

#[derive(Clone, Debug)]
pub enum Action {
    Init,
    Stage(Option<Change>),
    Unstage(Option<Change>),
    Commit(String),
    Switch(Branch),
    Create(String),
    Fetch,
    Pull,
    Push(String, String),
}
impl Action {
    pub fn changes_files(&self) -> bool {
        matches!(self, Self::Switch(_) | Self::Pull)
    }
    pub fn description(&self) -> &'static str {
        match self {
            Self::Init => "Initialize repository",
            Self::Stage(_) => "Stage changes",
            Self::Unstage(_) => "Unstage changes",
            Self::Commit(_) => "Commit",
            Self::Switch(_) => "Switch branch",
            Self::Create(_) => "Create branch",
            Self::Fetch => "Fetch",
            Self::Pull => "Pull",
            Self::Push(..) => "Push",
        }
    }

    pub fn apply(&self, root: &Path, expected: Option<&Snapshot>) -> Result<()> {
        if matches!(self, Self::Init) {
            run(root, &["init"], &[])?;
            return Ok(());
        }
        let expected = expected.context("Select a repository first")?;
        let branch = expected.branch.as_str();
        let head = expected.head.as_str();
        let current = status(root)?;
        ensure!(
            current.branch == branch && current.head == head,
            "HEAD changed. Review the refreshed repository and try again."
        );
        match self {
            Self::Init => unreachable!(),
            Self::Stage(change) | Self::Unstage(change) => {
                let unstage = matches!(self, Self::Unstage(_));
                let paths = if let Some(c) = change {
                    ensure!(
                        current.changes.contains(c),
                        "File status changed. Review changes again."
                    );
                    c.paths(unstage)
                } else {
                    ensure!(
                        !current.changes.iter().any(|c| c.conflict),
                        "Resolve and stage each conflict individually"
                    );
                    ensure!(
                        current.changes == expected.changes,
                        "File list changed. Review it before applying a bulk action."
                    );
                    vec![Path::new(".")]
                };
                let args: &[&str] = if !unstage {
                    &["add", "-A"]
                } else if head == "(initial)" {
                    &["rm", "--cached", "-r"]
                } else {
                    &["restore", "--staged"]
                };
                run(root, args, &paths)?;
            }
            Self::Commit(message) => {
                ensure!(!message.trim().is_empty(), "Enter a commit message");
                ensure!(current.staged() > 0, "Stage changes before committing");
                ensure!(
                    current
                        .changes
                        .iter()
                        .filter(|c| c.index != '.')
                        .eq(expected.changes.iter().filter(|c| c.index != '.')),
                    "Staged changes have been updated. Review the index before committing."
                );
                run(root, &["commit", "-m", message.trim()], &[])?;
            }
            Self::Create(name) => {
                let name = name.trim();
                ensure!(
                    !name.starts_with('-') && !name.is_empty() && name != "HEAD",
                    "Invalid branch name"
                );
                run(
                    root,
                    &["check-ref-format", &format!("refs/heads/{name}")],
                    &[],
                )?;
                run(root, &["switch", "--no-overwrite-ignore", "-c", name], &[])?;
            }
            Self::Switch(b) => {
                // Reuse an existing tracking branch when the remote row
                // is selected instead of trying to create it a second time.
                let local = expected.branches.iter().find(|l| {
                    !l.remote
                        && l.upstream.as_ref().is_some_and(|(remote, target)| {
                            target
                                .strip_prefix("refs/heads/")
                                .is_some_and(|name| format!("{remote}/{name}") == b.name)
                        })
                });
                if let (true, None) = (b.remote, local) {
                    run(
                        root,
                        &[
                            "switch",
                            "--no-overwrite-ignore",
                            "--track",
                            "--",
                            &b.reference(),
                        ],
                        &[],
                    )?;
                } else {
                    run(
                        root,
                        &[
                            "switch",
                            "--no-overwrite-ignore",
                            "--no-guess",
                            "--",
                            if b.remote {
                                &local.unwrap_or(b).name
                            } else {
                                &b.name
                            },
                        ],
                        &[],
                    )?;
                }
            }
            Self::Fetch => {
                run(root, &["fetch", "--all"], &[])?;
            }
            Self::Pull => {
                ensure!(
                    !current.upstream.is_empty(),
                    "Set an upstream before pulling"
                );
                run(
                    root,
                    &["pull", "--ff-only", "--no-rebase", "--no-autostash"],
                    &[],
                )?;
            }
            Self::Push(remote, target) => {
                ensure!(
                    branch != "(detached)" && target.starts_with("refs/heads/"),
                    "Select a branch before pushing"
                );
                run(
                    root,
                    &[
                        "push",
                        "--set-upstream",
                        "--",
                        remote,
                        &format!("HEAD:{target}"),
                    ],
                    &[],
                )?;
            }
        }
        Ok(())
    }
}

impl Review {
    pub fn notebook_patch(&self, root: &Path) -> Result<String> {
        use crate::{Book, project::files, recovery};
        let Self::File(c, staged) = self else {
            bail!("Select a notebook file")
        };
        let path = c.path.to_str().context("Use raw diff for this filename")?;
        let show = |rev: &str, name: &str| {
            run(
                root,
                &["show", "--no-textconv", &format!("{rev}:{name}")],
                &[],
            )
        };
        let before = if *staged {
            if c.index == 'A' {
                None
            } else {
                Some(show(
                    "HEAD",
                    c.old.as_deref().and_then(Path::to_str).unwrap_or(path),
                )?)
            }
        } else if c.work == '?' {
            None
        } else {
            Some(show("", path)?)
        };
        let after = if *staged {
            if c.index == 'D' {
                None
            } else {
                Some(show("", path)?)
            }
        } else if c.work == 'D' {
            None
        } else {
            Some(files::preview_bytes(root, &c.path).context("Cannot read notebook preview")?)
        };
        let sources = |data: Option<Vec<u8>>| -> Result<String> {
            match data {
                Some(data) => Ok(recovery::sources(&Book::parse(&data)?, false)),
                None => Ok(String::new()),
            }
        };
        Ok(recovery::differences(&sources(before)?, &sources(after)?).join("\n"))
    }
}

#[cfg(test)]
mod tests;
