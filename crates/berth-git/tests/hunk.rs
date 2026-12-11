//! S3b 计划 1 Task 1：改动块、单块补丁、应用到工作区、撤销快照与读文件。
mod common;

use berth_git::{PatchKind, parse_file_patch, single_hunk_patch};
use common::*;

fn lines(n: usize, tag: &str) -> String {
    (1..=n).map(|i| format!("{tag}{i}\n")).collect()
}

/// 三处分开的改动（第 2、15、30 行；第三处在文件末尾且末尾不换行）。
fn three_hunks(root: &std::path::Path) -> (berth_git::Shadow, String, String) {
    write(root, "f.txt", &lines(30, "line"));
    commit_all(root, "base");
    let s = shadow(root);
    let a = s.snapshot("a").unwrap();
    let mut body: Vec<String> = (1..=30).map(|i| format!("line{i}")).collect();
    body[1] = "CHANGED2".into();
    body[14] = "CHANGED15".into();
    body[29] = "CHANGED30".into();
    std::fs::write(root.join("f.txt"), body.join("\n")).unwrap();
    let b = s.snapshot("b").unwrap();
    (s, a.commit, b.commit)
}

#[test]
fn parses_hunks() {
    let root = repo("h1");
    let (s, a, b) = three_hunks(&root);
    let d = s.file_diff(&a, &b, "f.txt").unwrap();
    let fp = parse_file_patch(&d.patch).unwrap();
    assert_eq!(fp.kind, PatchKind::Modified);
    let nums: Vec<_> = fp
        .hunks
        .iter()
        .map(|h| (h.old_start, h.old_lines, h.new_start, h.new_lines))
        .collect();
    assert_eq!(nums.len(), 3, "{nums:?}");
    assert_eq!(nums[0], (1, 5, 1, 5));
    assert!(fp.hunks[2].text.contains("\\ No newline at end of file"));
    // 新增、删除、改名、二进制
    write(&root, "new.txt", "n1\nn2\n");
    std::fs::remove_file(root.join("README.md")).unwrap();
    std::fs::write(root.join("bin.dat"), [0u8, 1, 2]).unwrap();
    let c = s.snapshot("c").unwrap();
    let added = parse_file_patch(&s.file_diff(&b, &c.commit, "new.txt").unwrap().patch).unwrap();
    assert_eq!(added.kind, PatchKind::Added);
    assert_eq!(
        (
            added.hunks[0].old_start,
            added.hunks[0].old_lines,
            added.hunks[0].new_start,
            added.hunks[0].new_lines
        ),
        (0, 0, 1, 2)
    );
    let deleted =
        parse_file_patch(&s.file_diff(&b, &c.commit, "README.md").unwrap().patch).unwrap();
    assert_eq!(deleted.kind, PatchKind::Deleted);
    let binary = parse_file_patch(&s.file_diff(&b, &c.commit, "bin.dat").unwrap().patch).unwrap();
    assert_eq!(binary.kind, PatchKind::Other);
    assert!(binary.hunks.is_empty());
}

#[test]
fn single_hunk_reverts_cleanly() {
    let root = repo("h2");
    let (s, a, b) = three_hunks(&root);
    let before = fingerprint(&root.join(".git"));
    let fp = parse_file_patch(&s.file_diff(&a, &b, "f.txt").unwrap().patch).unwrap();
    let patch = single_hunk_patch(&fp, 1).unwrap();
    s.apply_to_worktree(&patch, true, true).unwrap();
    s.apply_to_worktree(&patch, true, false).unwrap();
    let now = std::fs::read_to_string(root.join("f.txt")).unwrap();
    assert!(now.contains("CHANGED2") && now.contains("CHANGED30"));
    assert!(now.contains("line15\n") && !now.contains("CHANGED15"));
    assert!(single_hunk_patch(&fp, 3).is_none());
    assert_eq!(fingerprint(&root.join(".git")), before);
}

#[test]
fn conflicting_revert_leaves_file_untouched() {
    let root = repo("h3");
    let (s, a, b) = three_hunks(&root);
    let fp = parse_file_patch(&s.file_diff(&a, &b, "f.txt").unwrap().patch).unwrap();
    let patch = single_hunk_patch(&fp, 0).unwrap();
    let edited = std::fs::read_to_string(root.join("f.txt"))
        .unwrap()
        .replace("CHANGED2", "USER EDIT");
    std::fs::write(root.join("f.txt"), &edited).unwrap();
    assert!(s.apply_to_worktree(&patch, true, true).is_err());
    assert!(s.apply_to_worktree(&patch, true, false).is_err());
    assert_eq!(std::fs::read_to_string(root.join("f.txt")).unwrap(), edited);
}

#[test]
fn revert_added_and_deleted_files() {
    let root = repo("h4");
    write(&root, "gone.txt", "g1\ng2\n");
    commit_all(&root, "gone");
    let s = shadow(&root);
    let a = s.snapshot("a").unwrap();
    write(&root, "new.txt", "n1\nn2\n");
    std::fs::remove_file(root.join("gone.txt")).unwrap();
    let b = s.snapshot("b").unwrap();
    for path in ["new.txt", "gone.txt"] {
        let fp = parse_file_patch(&s.file_diff(&a.commit, &b.commit, path).unwrap().patch).unwrap();
        s.apply_to_worktree(&single_hunk_patch(&fp, 0).unwrap(), true, false)
            .unwrap();
    }
    assert!(!root.join("new.txt").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("gone.txt")).unwrap(),
        "g1\ng2\n"
    );
}

#[test]
fn crlf_worktree_reverts() {
    let root = repo("h5");
    git(&root, &["config", "core.autocrlf", "true"]);
    std::fs::write(root.join("c.txt"), "a\r\nb\r\nc\r\n").unwrap();
    commit_all(&root, "crlf");
    let s = shadow(&root);
    let a = s.snapshot("a").unwrap();
    std::fs::write(root.join("c.txt"), "a\r\nB\r\nc\r\n").unwrap();
    let b = s.snapshot("b").unwrap();
    let fp = parse_file_patch(&s.file_diff(&a.commit, &b.commit, "c.txt").unwrap().patch).unwrap();
    s.apply_to_worktree(&single_hunk_patch(&fp, 0).unwrap(), true, false)
        .unwrap();
    assert_eq!(
        std::fs::read(root.join("c.txt")).unwrap(),
        b"a\r\nb\r\nc\r\n"
    );
}

#[test]
fn undo_ref_and_restore() {
    let root = repo("h6");
    write(&root, "u.txt", "original\n");
    let s = shadow(&root);
    let snap = s.snapshot("undo").unwrap();
    assert_eq!(s.undo_commit(), None);
    s.pin_undo(&snap.commit).unwrap();
    assert_eq!(s.undo_commit().as_deref(), Some(snap.commit.as_str()));
    write(&root, "u.txt", "changed\n");
    write(&root, "extra.txt", "not in snapshot\n");
    s.restore_file(&snap.commit, "u.txt").unwrap();
    s.restore_file(&snap.commit, "extra.txt").unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("u.txt")).unwrap(),
        "original\n"
    );
    assert!(!root.join("extra.txt").exists());
    s.gc().unwrap();
    assert!(s.is_complete(&s.undo_commit().unwrap()).unwrap());
}

#[cfg(unix)]
#[test]
fn restore_keeps_the_executable_bit() {
    use std::os::unix::fs::PermissionsExt;
    let root = repo("h6b");
    write(&root, "run.sh", "#!/bin/sh\n");
    std::fs::set_permissions(root.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let s = shadow(&root);
    let snap = s.snapshot("x").unwrap();
    std::fs::remove_file(root.join("run.sh")).unwrap();
    s.restore_file(&snap.commit, "run.sh").unwrap();
    let mode = std::fs::metadata(root.join("run.sh"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111);
}

#[test]
fn worktree_hash_and_read_file() {
    let root = repo("h7");
    write(&root, "x.txt", "content\n");
    let s = shadow(&root);
    let expect = git(&root, &["hash-object", "x.txt"]);
    assert_eq!(s.worktree_hash("x.txt").unwrap(), expect.trim());
    assert_eq!(s.worktree_hash("nope.txt").unwrap(), "");
    let snap = s.snapshot("r").unwrap();
    assert_eq!(
        s.read_file(&snap.commit, "x.txt").unwrap().unwrap(),
        b"content\n"
    );
    assert_eq!(s.read_file(&snap.commit, "nope.txt").unwrap(), None);
}

#[test]
fn default_branch_fallbacks() {
    let root = repo("h8");
    assert_eq!(shadow(&root).default_branch(), "main");
    let other = tmp("h8b");
    git(&other, &["init", "-q", "-b", "master"]);
    git(&other, &["config", "user.name", "t"]);
    git(&other, &["config", "user.email", "t@t"]);
    git(&other, &["commit", "-q", "--allow-empty", "-m", "x"]);
    assert_eq!(shadow(&other).default_branch(), "master");
}
