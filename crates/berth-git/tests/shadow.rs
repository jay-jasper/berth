//! S3a 计划 1 Task 1：找 git、定位工作区、影子仓库。
mod common;

use berth_git::{Git, GitError, Shadow, locate};
use common::*;

#[test]
fn probe_finds_git() {
    let g = Git::probe().unwrap();
    assert!(g.version() >= (2, 30), "{:?}", g.version());
    assert!(matches!(
        Git::probe_at(std::path::Path::new("/nonexistent/git-binary")),
        Err(GitError::Unavailable(_))
    ));
}

#[test]
fn locate_finds_root_from_subdir() {
    let g = Git::probe().unwrap();
    let root = repo("loc");
    std::fs::create_dir_all(root.join("a/b")).unwrap();
    let wt = locate(&g, &root.join("a/b")).unwrap();
    assert_eq!(wt.root, root);
    assert_eq!(wt.common_dir, root.join(".git"));
    assert_eq!(wt.repo_id.len(), 16);
    assert!(matches!(
        locate(&g, &tmp("norepo")),
        Err(GitError::NotARepo)
    ));
}

#[test]
fn linked_worktree_shares_repo_id() {
    let g = Git::probe().unwrap();
    let root = repo("wt");
    let other = tmp("wt-other").join("w2");
    git(
        &root,
        &["worktree", "add", "-q", other.to_str().unwrap(), "-b", "b2"],
    );
    let (a, b) = (locate(&g, &root).unwrap(), locate(&g, &other).unwrap());
    assert_eq!(a.repo_id, b.repo_id);
    assert_eq!(a.common_dir, b.common_dir);
    assert_ne!(a.root, b.root);
    assert_ne!(a.tree_key, b.tree_key);
}

#[test]
fn locate_handles_odd_paths() {
    let g = Git::probe().unwrap();
    let root = tmp("odd").join("我的 repo");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    let wt = locate(&g, &root).unwrap();
    assert_eq!(wt.root, plain(&root.canonicalize().unwrap()));
}

#[test]
fn shadow_is_bare_with_alternates() {
    let g = Git::probe().unwrap();
    let root = repo("sh");
    let data = tmp("sh-data");
    let before = fingerprint(&root.join(".git"));
    let wt = locate(&g, &root).unwrap();
    let s = Shadow::open(&g, &data, &wt).unwrap();
    assert_eq!(
        s.dir(),
        data.join("shadow").join(format!("{}.git", wt.repo_id))
    );
    let alt = std::fs::read_to_string(s.dir().join("objects/info/alternates")).unwrap();
    assert_eq!(
        std::path::Path::new(alt.trim()).canonicalize().unwrap(),
        root.join(".git").join("objects").canonicalize().unwrap()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(s.dir()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    Shadow::open(&g, &data, &wt).unwrap();
    assert_eq!(fingerprint(&root.join(".git")), before);
}
