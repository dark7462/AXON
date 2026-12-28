use super::*;
use std::fs;

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(inspect(root, None, 60).unwrap().is_none());
    Action::Init.apply(root, None).unwrap();
    for (key, value) in [
        ("user.name", "Test"),
        ("user.email", "test@example.invalid"),
        ("commit.gpgsign", "false"),
        ("core.hooksPath", "/dev/null"),
    ] {
        text(root, &["config", key, value]).unwrap();
    }
    text(root, &["symbolic-ref", "HEAD", "refs/heads/main"]).unwrap();
    assert!(scan(root).commits.is_empty());
    dir
}
fn scan(root: &Path) -> Snapshot {
    inspect(root, None, 60).unwrap().unwrap()
}
fn apply(root: &Path, action: Action) {
    let s = scan(root);
    action.apply(root, Some(&s)).unwrap();
}
fn commit(root: &Path, name: &str) {
    apply(root, Action::Stage(None));
    apply(root, Action::Commit(name.into()));
}
fn switch(root: &Path, name: &str) {
    let b = scan(root)
        .branches
        .into_iter()
        .find(|b| b.name == name)
        .unwrap();
    apply(root, Action::Switch(b));
}

#[test]
fn stage_literal_paths_partial_commits_and_renames() {
    let temp = fixture();
    let root = temp.path();
    // Windows filenames cannot contain `:`/`*`/newlines; keep leading-dash and
    // whitespace coverage there while Unix retains pathspec-magic coverage.
    #[cfg(windows)]
    let name = "- new file.txt";
    #[cfg(not(windows))]
    let name = ":(glob)* new\nfile.txt";
    let file = root.join(name);
    fs::write(&file, "one\n").unwrap();
    fs::write(root.join("other"), "untracked").unwrap();
    let c = scan(root)
        .changes
        .into_iter()
        .find(|c| c.path == Path::new(name))
        .unwrap();
    assert!(
        Review::File(c.clone(), false)
            .patch(root)
            .unwrap()
            .contains("+one")
    );
    apply(root, Action::Stage(Some(c)));
    assert_eq!(scan(root).staged(), 1);
    apply(root, Action::Unstage(None));
    assert_eq!(scan(root).unstaged(), 2);
    commit(root, "First");
    fs::write(&file, "two\n").unwrap();
    apply(root, Action::Stage(None));
    fs::write(&file, "three\n").unwrap();
    let s = scan(root);
    let c = s.changes[0].clone();
    assert_eq!((c.index, c.work), ('M', 'M'));
    assert!(
        Review::File(c.clone(), true)
            .patch(root)
            .unwrap()
            .contains("+two")
    );
    assert!(
        Review::File(c.clone(), false)
            .patch(root)
            .unwrap()
            .contains("+three")
    );
    apply(root, Action::Commit("Staged only".into()));
    assert!(Action::Unstage(None).apply(root, Some(&s)).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "three\n");
    let s = scan(root);
    assert_eq!((s.staged(), s.unstaged()), (0, 1));
    assert!(Review::Commit(s.head).patch(root).unwrap().contains("+two"));
    commit(root, "Third");
    fs::rename(&file, root.join("-renamed")).unwrap();
    apply(root, Action::Stage(None));
    let c = scan(root).changes.remove(0);
    assert_eq!(c.old.as_deref(), Some(Path::new(name)));
    apply(root, Action::Unstage(Some(c)));
    assert_eq!(scan(root).unstaged(), 2);
    assert_eq!(scan(root).staged(), 0);
}

#[test]
fn notebook_source_and_json_are_separate() {
    let temp = fixture();
    let root = temp.path();
    let write = |src: &str| {
        let mut b = crate::Book::default();
        b.cells = vec![crate::Cell::new("markdown", src)];
        fs::write(root.join("lab.ipynb"), b.encode(false).unwrap()).unwrap();
    };
    write("initial");
    commit(root, "Add notebook");
    write("staged");
    apply(root, Action::Stage(None));
    write("working");
    let item = scan(root).changes.remove(0);
    let staged = Review::File(item.clone(), true);
    let working = Review::File(item, false);
    let a = staged.notebook_patch(root).unwrap();
    let b = working.notebook_patch(root).unwrap();
    assert!(a.contains("-initial") && a.contains("+staged"), "{a}");
    assert!(b.contains("-staged") && b.contains("+working"), "{b}");
    assert!(!a.contains("source") && staged.patch(root).unwrap().contains("source"));
}

#[test]
fn graph_filter_detached_and_conflict() {
    let temp = fixture();
    let root = temp.path();
    let file = root.join("file");
    fs::write(&file, "base\n").unwrap();
    commit(root, "Base");
    apply(root, Action::Create("topic".into()));
    fs::write(&file, "topic\n").unwrap();
    commit(root, "Experiment");
    switch(root, "main");
    fs::write(&file, "main\n").unwrap();
    commit(root, "Main");
    let s = scan(root);
    assert_eq!(s.commits.len(), 3);
    let topic = s.branches.iter().find(|b| b.name == "topic").unwrap();
    assert!(
        Review::Compare(topic.clone())
            .patch(root)
            .unwrap()
            .contains("+topic")
    );
    assert!(s.commits.iter().any(|c| c.lane == 1));
    assert_eq!(
        inspect(root, Some("refs/heads/topic"), 60)
            .unwrap()
            .unwrap()
            .commits
            .len(),
        2
    );
    assert!(inspect(root, None, 2).unwrap().unwrap().more);
    assert!(text(root, &["merge", "topic"]).is_err());
    let c = scan(root).changes.remove(0);
    assert!(c.conflict);
    assert!(Action::Stage(None).apply(root, Some(&s)).is_err());
    fs::write(&file, "combined\n").unwrap();
    apply(root, Action::Stage(Some(c)));
    apply(root, Action::Commit("Merge".into()));
    assert_eq!(scan(root).commits[0].edges.len(), 2);
    text(root, &["switch", "--detach", "HEAD"]).unwrap();
    let s = scan(root);
    assert_eq!(s.title(), &s.head[..8]);
}

#[test]
fn publish_track_fetch_and_fast_forward_using_only_local_paths() {
    let remote = tempfile::tempdir().unwrap();
    let a = fixture();
    let b = fixture();
    text(remote.path(), &["init", "--bare"]).unwrap();
    for dir in [a.path(), b.path()] {
        text(
            dir,
            &["remote", "add", "origin", remote.path().to_str().unwrap()],
        )
        .unwrap();
    }
    let push = || {
        apply(
            a.path(),
            Action::Push("origin".into(), "refs/heads/main".into()),
        )
    };
    fs::write(a.path().join("file"), "first").unwrap();
    commit(a.path(), "First");
    push();
    assert_eq!(scan(a.path()).upstream, "origin/main");
    text(b.path(), &["symbolic-ref", "HEAD", "refs/heads/empty"]).unwrap();
    apply(b.path(), Action::Fetch);
    switch(b.path(), "origin/main");
    assert_eq!(scan(b.path()).branch, "main");
    fs::write(a.path().join("file"), "second").unwrap();
    commit(a.path(), "Second");
    assert_eq!(scan(a.path()).ahead, 1);
    push();
    apply(b.path(), Action::Fetch);
    assert_eq!(scan(b.path()).behind, 1);
    apply(b.path(), Action::Pull);
    assert_eq!(fs::read_to_string(b.path().join("file")).unwrap(), "second");
    switch(b.path(), "origin/main");
    fs::write(b.path().join("local"), "local").unwrap();
    commit(b.path(), "Local");
    let local = scan(b.path());
    fs::write(a.path().join("remote"), "remote").unwrap();
    commit(a.path(), "Remote");
    push();
    assert!(Action::Pull.apply(b.path(), Some(&local)).is_err());
    assert_eq!(scan(b.path()).head, local.head);
}

#[test]
fn do_not_commit_an_index_updated_by_another_process() {
    let temp = fixture();
    let root = temp.path();
    fs::write(root.join("notes"), "one").unwrap();
    apply(root, Action::Stage(None));
    let first = scan(root);
    fs::write(root.join("notes"), "two").unwrap();
    apply(root, Action::Stage(None));
    assert!(
        Action::Commit("old".into())
            .apply(root, Some(&first))
            .is_err()
    );
    assert!(scan(root).commits.is_empty());
}
