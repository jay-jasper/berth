//! S3a 计划 1 Task 3：快照之间、未提交、相对分支的 diff。
mod common;

use berth_git::{EMPTY_TREE, FileStatus, MAX_PATCH};
use common::*;

#[test]
fn diff_lists_files_and_counts() {
    let root = repo("d1");
    write(&root, "mod.txt", "one\ntwo\nthree\n");
    write(&root, "gone.txt", "bye\n");
    let s = shadow(&root);
    let a = s.snapshot("a").unwrap();
    write(&root, "mod.txt", "one\nTWO\nthree\nfour\n");
    write(&root, "new.txt", "n1\nn2\n");
    std::fs::remove_file(root.join("gone.txt")).unwrap();
    let b = s.snapshot("b").unwrap();
    let d = s.diff(&a.commit, &b.commit, &[], false).unwrap();
    let got: Vec<_> = d
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.status, f.insertions, f.deletions))
        .collect();
    assert_eq!(
        got,
        [
            ("gone.txt", FileStatus::Deleted, 0, 1),
            ("mod.txt", FileStatus::Modified, 2, 1),
            ("new.txt", FileStatus::Added, 2, 0),
        ]
    );
    assert!(d.patch.starts_with("diff --git a/"), "{}", d.patch);
    assert!(d.patch.contains("+TWO") && d.patch.contains("-two"));
    assert!(!d.truncated);
}

#[test]
fn renames_are_detected() {
    let root = repo("d2");
    write(
        &root,
        "old/name.txt",
        "same content\nline two\nline three\n",
    );
    let s = shadow(&root);
    let a = s.snapshot("a").unwrap();
    std::fs::create_dir_all(root.join("new")).unwrap();
    std::fs::rename(root.join("old/name.txt"), root.join("new/renamed.txt")).unwrap();
    let b = s.snapshot("b").unwrap();
    let d = s.diff(&a.commit, &b.commit, &[], true).unwrap();
    assert_eq!(d.files.len(), 1, "{:?}", d.files);
    let f = &d.files[0];
    assert_eq!(f.status, FileStatus::Renamed);
    assert_eq!(
        (f.path.as_str(), f.old_path.as_deref()),
        ("new/renamed.txt", Some("old/name.txt"))
    );
}

#[test]
fn binary_files_have_no_patch_body() {
    let root = repo("d3");
    std::fs::write(root.join("b.bin"), [0u8, 1, 2, 3]).unwrap();
    let s = shadow(&root);
    let a = s.snapshot("a").unwrap();
    std::fs::write(root.join("b.bin"), [0u8, 9, 9, 9, 9]).unwrap();
    let b = s.snapshot("b").unwrap();
    let d = s.diff(&a.commit, &b.commit, &[], false).unwrap();
    let f = &d.files[0];
    assert!(f.binary);
    assert_eq!((f.insertions, f.deletions), (0, 0));
    assert!(d.patch.contains("Binary files"), "{}", d.patch);
}

#[test]
fn excluded_paths_do_not_appear() {
    let root = repo("d4");
    let s = shadow(&root);
    let a = s.snapshot("a").unwrap();
    write(&root, "secret.txt", "HIDDEN\n");
    write(&root, "shown.txt", "ok\n");
    let b = s.snapshot("b").unwrap();
    let d = s
        .diff(&a.commit, &b.commit, &["secret.txt".to_string()], false)
        .unwrap();
    assert_eq!(
        d.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
        ["shown.txt"]
    );
    assert!(!d.patch.contains("HIDDEN"));
}

#[test]
fn stat_only_skips_patch() {
    let root = repo("d5");
    let s = shadow(&root);
    let a = s.snapshot("a").unwrap();
    write(&root, "x.txt", "x\n");
    let b = s.snapshot("b").unwrap();
    let d = s.diff(&a.commit, &b.commit, &[], true).unwrap();
    assert_eq!(d.files.len(), 1);
    assert!(d.patch.is_empty());
}

#[test]
fn patch_is_truncated_at_limit() {
    let root = repo("d6");
    let s = shadow(&root);
    let a = s.snapshot("a").unwrap();
    // 6 个各约 900 KiB 的文本文件：每个都在大小上限以内，合起来超过 4 MiB。
    let line = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde\n";
    let body = line.repeat(900 * 1024 / line.len());
    for i in 0..6 {
        write(&root, &format!("f{i}.txt"), &body);
    }
    let b = s.snapshot("b").unwrap();
    let d = s.diff(&a.commit, &b.commit, &[], false).unwrap();
    assert_eq!(d.files.len(), 6);
    assert!(d.truncated);
    assert!(d.patch.len() <= MAX_PATCH);
    assert!(d.patch.ends_with('\n'));
}

#[test]
fn uncommitted_matches_git_status() {
    let root = repo("d7");
    let s = shadow(&root);
    let head = s.user_head_tree().unwrap().unwrap();
    let clean = s.snapshot("c").unwrap();
    assert!(
        s.diff(&head, &clean.commit, &[], true)
            .unwrap()
            .files
            .is_empty()
    );
    write(&root, "README.md", "changed\n");
    write(&root, "untracked.txt", "u\n");
    let snap = s.snapshot("d").unwrap();
    let d = s.diff(&head, &snap.commit, &[], true).unwrap();
    let got: Vec<_> = d
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.status))
        .collect();
    assert_eq!(
        got,
        [
            ("README.md", FileStatus::Modified),
            ("untracked.txt", FileStatus::Added)
        ]
    );
}

#[test]
fn uncommitted_without_head() {
    let root = tmp("d8");
    git(&root, &["init", "-q", "-b", "main"]);
    write(&root, "a.txt", "a\n");
    write(&root, "b.txt", "b\n");
    let s = shadow(&root);
    assert_eq!(s.user_head_tree().unwrap(), None);
    let snap = s.snapshot("s").unwrap();
    let d = s.diff(EMPTY_TREE, &snap.commit, &[], true).unwrap();
    assert_eq!(d.files.len(), 2);
    assert!(d.files.iter().all(|f| f.status == FileStatus::Added));
}

#[test]
fn merge_base_diff() {
    let root = repo("d9");
    git(&root, &["checkout", "-q", "-b", "feature"]);
    write(&root, "feature.txt", "f\n");
    commit_all(&root, "feature commit");
    git(&root, &["checkout", "-q", "main"]);
    write(&root, "main-later.txt", "m\n");
    commit_all(&root, "main moved on");
    git(&root, &["checkout", "-q", "feature"]);
    write(&root, "wip.txt", "w\n");
    let s = shadow(&root);
    let base = s.merge_base_tree("main").unwrap();
    let snap = s.snapshot("s").unwrap();
    let d = s.diff(&base, &snap.commit, &[], true).unwrap();
    assert_eq!(
        d.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
        ["feature.txt", "wip.txt"]
    );
    assert!(s.merge_base_tree("no-such-branch").is_err());
}

#[test]
fn user_diff_config_does_not_change_format() {
    let g = berth_git::Git::probe().unwrap();
    if g.version() < (2, 32) {
        return; // GIT_CONFIG_GLOBAL 需要 2.32
    }
    let root = repo("d10");
    let cfg = tmp("d10-cfg").join("gitconfig");
    std::fs::write(&cfg, "[diff]\n\tnoprefix = true\n\tmnemonicPrefix = true\n").unwrap();
    let g = g
        .with_env("GIT_CONFIG_NOSYSTEM", "1")
        // Windows 上 canonicalize 给的 verbatim 前缀（`\\?\`）git 不认。
        .with_env(
            "GIT_CONFIG_GLOBAL",
            cfg.to_string_lossy().trim_start_matches(r"\\?\"),
        );
    let wt = berth_git::locate(&g, &root).unwrap();
    let s = berth_git::Shadow::open(&g, &tmp("d10-data"), &wt).unwrap();
    let a = s.snapshot("a").unwrap();
    write(&root, "x.txt", "x\n");
    let b = s.snapshot("b").unwrap();
    let d = s.diff(&a.commit, &b.commit, &[], false).unwrap();
    assert!(
        d.patch.contains("diff --git a/x.txt b/x.txt"),
        "{}",
        d.patch
    );
}
