//! S3c：用户仓库的 worktree 操作。

mod common;
use common::*;

use berth_git::*;

#[test]
fn list_add_and_remove() {
    let root = repo("wt1");
    let g = isolated();
    let l = list_worktrees(&g, &root).unwrap();
    assert_eq!(l.len(), 1);
    assert!(l[0].main);
    assert_eq!(plain(&l[0].path.canonicalize().unwrap()), root);
    assert_eq!(l[0].branch.as_deref(), Some("main"));

    let path = default_worktree_path(&root, "feat/x");
    assert!(!branch_exists(&g, &root, "feat/x").unwrap());
    add_worktree(&g, &root, &path, "feat/x", "main").unwrap();
    assert!(branch_exists(&g, &root, "feat/x").unwrap());
    let l = list_worktrees(&g, &root).unwrap();
    assert_eq!(l.len(), 2);
    assert_eq!(l[1].branch.as_deref(), Some("feat/x"));
    assert!(!l[1].main);
    assert_eq!(
        plain(&main_root(&g, &path).unwrap().canonicalize().unwrap()),
        root
    );
    assert!(path.join("README.md").exists());

    // 干净的可以删
    remove_worktree(&g, &root, &path, false).unwrap();
    assert!(!path.exists());
    assert_eq!(list_worktrees(&g, &root).unwrap().len(), 1);
    // 分支还在
    assert!(branch_exists(&g, &root, "feat/x").unwrap());
}

#[test]
fn dirty_worktrees_need_force() {
    let root = repo("wt2");
    let g = isolated();
    let path = default_worktree_path(&root, "d");
    add_worktree(&g, &root, &path, "d", "main").unwrap();
    assert!(dirty_files(&g, &path, 20).unwrap().is_empty());
    // 只有被忽略的文件：不算脏
    write(&path, ".gitignore", "*.log\n");
    git(&path, &["add", ".gitignore"]);
    git(&path, &["commit", "-q", "-m", "ignore"]);
    write(&path, "x.log", "l\n");
    assert!(dirty_files(&g, &path, 20).unwrap().is_empty());
    // 未跟踪与修改
    write(&path, "new.txt", "n\n");
    write(&path, "README.md", "changed\n");
    let d = dirty_files(&g, &path, 20).unwrap();
    assert!(
        d.contains(&"new.txt".to_string()) && d.contains(&"README.md".to_string()),
        "{d:?}"
    );
    assert_eq!(dirty_files(&g, &path, 1).unwrap().len(), 1);
    assert!(remove_worktree(&g, &root, &path, false).is_err());
    assert!(path.exists());
    remove_worktree(&g, &root, &path, true).unwrap();
    assert!(!path.exists());
}

#[test]
fn branches_and_names() {
    let root = repo("wt3");
    let g = isolated();
    assert!(check_branch_name(&g, &root, "ok/name").is_ok());
    // 起点不能是选项
    let odd = default_worktree_path(&root, "odd");
    assert!(add_worktree(&g, &root, &odd, "odd", "--force").is_err());
    assert!(!odd.exists());
    for bad in ["", "-x", "a..b", "a b", "x~1"] {
        assert!(check_branch_name(&g, &root, bad).is_err(), "{bad:?}");
    }
    let path = default_worktree_path(&root, "u");
    add_worktree(&g, &root, &path, "u", "main").unwrap();
    write(&path, "u.txt", "u\n");
    git(&path, &["add", "u.txt"]);
    git(&path, &["commit", "-q", "-m", "u"]);
    remove_worktree(&g, &root, &path, false).unwrap();
    assert!(!is_merged(&g, &root, "u", "main").unwrap());
    // 未合并：-d 拒绝，-D 删除
    assert!(delete_branch(&g, &root, "u", false).is_err());
    delete_branch(&g, &root, "u", true).unwrap();
    assert!(!branch_exists(&g, &root, "u").unwrap());
    // 已合并：-d 可以
    git(&root, &["branch", "m"]);
    assert!(is_merged(&g, &root, "m", "main").unwrap());
    delete_branch(&g, &root, "m", false).unwrap();
}

#[test]
fn external_worktrees_are_listed() {
    let root = repo("wt4");
    let g = isolated();
    let other = tmp("wt4-ext").join("ext");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "ext",
            other.to_str().unwrap(),
        ],
    );
    let l = list_worktrees(&g, &root).unwrap();
    assert!(l.iter().any(|w| w.branch.as_deref() == Some("ext")));
    // 目录被手动删掉：prunable
    std::fs::remove_dir_all(&other).unwrap();
    let l = list_worktrees(&g, &root).unwrap();
    assert!(
        l.iter()
            .any(|w| w.branch.as_deref() == Some("ext") && w.prunable)
    );
    assert!(head_short(&g, &root).unwrap().len() >= 4);
}

#[test]
fn file_lists_are_relative_and_bounded() {
    let root = repo("lf1");
    let g = isolated();
    write(&root, "a/one.txt", "1");
    write(&root, "a/b/two.txt", "2");
    let (files, more) = list_files(&g, &root.join("a"), 10, 1000).unwrap();
    assert_eq!(
        (files, more),
        (vec!["b/two.txt".into(), "one.txt".into()], false)
    );
    assert!(list_files(&g, &root, 1, 1000).unwrap().1);
    assert!(list_files(&g, &root, 10, 3).unwrap().1);
}
