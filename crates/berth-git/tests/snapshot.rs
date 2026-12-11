//! S3a 计划 1 Task 2：工作区快照与捕获集。
mod common;

use berth_git::{Reason, Snapshot};
use common::*;

fn files(s: &berth_git::Shadow, snap: &Snapshot) -> Vec<String> {
    s.tree_files(&snap.tree).unwrap()
}

fn reasons(snap: &Snapshot) -> Vec<(String, Reason)> {
    let mut v: Vec<_> = snap
        .uncaptured
        .iter()
        .map(|u| (u.path.clone(), u.reason))
        .collect();
    v.sort();
    v
}

#[test]
fn captures_tracked_untracked_and_deletions() {
    let root = repo("s1");
    write(&root, "keep.txt", "k\n");
    write(&root, "gone.txt", "g\n");
    commit_all(&root, "two");
    let before = fingerprint(&root.join(".git"));
    write(&root, "keep.txt", "changed\n");
    write(&root, "new/untracked.txt", "u\n");
    std::fs::remove_file(root.join("gone.txt")).unwrap();
    let s = shadow(&root);
    let snap = s.snapshot("m").unwrap();
    assert_eq!(
        files(&s, &snap),
        ["README.md", "keep.txt", "new/untracked.txt"]
    );
    assert!(snap.uncaptured.is_empty());
    assert_eq!(snap.commit.len(), 40);
    assert_eq!(fingerprint(&root.join(".git")), before);
}

#[test]
fn ignored_files_stay_out_but_forced_ones_stay_in() {
    let root = repo("s2");
    write(&root, ".gitignore", "*.gen\n");
    write(&root, "forced.gen", "f\n");
    git(&root, &["add", "-f", "forced.gen", ".gitignore"]);
    git(&root, &["commit", "-q", "-m", "forced"]);
    write(&root, "a.gen", "ignored\n");
    write(&root, "local.tmp", "excluded by info/exclude\n");
    std::fs::write(root.join(".git/info/exclude"), "*.tmp\n").unwrap();
    let before = fingerprint(&root.join(".git"));
    let s = shadow(&root);
    let snap = s.snapshot("m").unwrap();
    assert_eq!(files(&s, &snap), [".gitignore", "README.md", "forced.gen"]);
    assert_eq!(fingerprint(&root.join(".git")), before);
}

#[test]
fn secrets_and_large_files_are_uncaptured() {
    let root = repo("s3");
    write(&root, "config/.env.local", "COMMITTED=1\n");
    commit_all(&root, "oops");
    write(&root, "config/.env.local", "NEWSECRET_TRACKED=1\n");
    write(&root, ".env", "NEWSECRET_UNTRACKED=1\n");
    write(&root, "id_rsa", "NEWSECRET_KEY\n");
    std::fs::write(root.join("big.bin"), vec![b'x'; 1024 * 1024 + 1]).unwrap();
    write(&root, "ok.txt", "fine\n");
    let before = fingerprint(&root.join(".git"));
    let s = shadow(&root);
    let snap = s.snapshot("m").unwrap();
    assert_eq!(files(&s, &snap), ["README.md", "ok.txt"]);
    assert_eq!(
        reasons(&snap),
        [
            (".env".to_string(), Reason::Secret),
            ("big.bin".to_string(), Reason::TooLarge),
            ("config/.env.local".to_string(), Reason::Secret),
            ("id_rsa".to_string(), Reason::Secret),
        ]
    );
    let big = snap
        .uncaptured
        .iter()
        .find(|u| u.path == "big.bin")
        .unwrap();
    assert_eq!(big.size, 1024 * 1024 + 1);
    for needle in ["NEWSECRET_TRACKED", "NEWSECRET_UNTRACKED", "NEWSECRET_KEY"] {
        assert!(!objects_contain(s.dir(), needle), "{needle} leaked");
    }
    assert_eq!(fingerprint(&root.join(".git")), before);
}

#[test]
fn force_tracked_secret_is_still_uncaptured() {
    // 用户忽略了 .env 却又强制跟踪它：强制加的那一步不能把它带进快照。
    let root = repo("s3b");
    write(&root, ".gitignore", ".env\n*.gen\n");
    write(&root, ".env", "OLD=1\n");
    write(&root, "keep.gen", "kept\n");
    git(&root, &["add", "-f", ".env", "keep.gen", ".gitignore"]);
    git(&root, &["commit", "-q", "-m", "forced secret"]);
    write(&root, ".env", "FORCED_SECRET=1\n");
    let s = shadow(&root);
    let snap = s.snapshot("m").unwrap();
    assert_eq!(files(&s, &snap), [".gitignore", "README.md", "keep.gen"]);
    assert_eq!(reasons(&snap), [(".env".to_string(), Reason::Secret)]);
    assert!(!objects_contain(s.dir(), "FORCED_SECRET"));
}

#[test]
fn file_growing_past_limit_leaves_the_index() {
    let root = repo("s4");
    write(&root, "grow.txt", "small\n");
    let s = shadow(&root);
    let first = s.snapshot("m").unwrap();
    assert!(files(&s, &first).contains(&"grow.txt".to_string()));
    let mut big = String::from("GROWN_MARKER\n");
    big.push_str(&"y".repeat(1024 * 1024 + 10));
    write(&root, "grow.txt", &big);
    let second = s.snapshot("m").unwrap();
    assert!(!files(&s, &second).contains(&"grow.txt".to_string()));
    assert_eq!(
        reasons(&second),
        [("grow.txt".to_string(), Reason::TooLarge)]
    );
    assert!(!objects_contain(s.dir(), "GROWN_MARKER"));
    // 缩回去之后又被捕获
    write(&root, "grow.txt", "small again\n");
    let third = s.snapshot("m").unwrap();
    assert!(files(&s, &third).contains(&"grow.txt".to_string()));
    assert!(third.uncaptured.is_empty());
}

#[test]
fn nested_repos_are_skipped_and_listed() {
    let root = repo("s5");
    let empty = root.join("vendor/empty");
    std::fs::create_dir_all(&empty).unwrap();
    git(&empty, &["init", "-q"]);
    let full = root.join("vendor/full");
    std::fs::create_dir_all(&full).unwrap();
    git(&full, &["init", "-q", "-b", "main"]);
    write(&full, "inner.txt", "INNER_MARKER\n");
    commit_all(&full, "inner");
    write(&root, "vendor/plain.txt", "p\n");
    let before = fingerprint(&root.join(".git"));
    let s = shadow(&root);
    let snap = s.snapshot("m").unwrap();
    assert_eq!(files(&s, &snap), ["README.md", "vendor/plain.txt"]);
    assert_eq!(
        reasons(&snap),
        [
            ("vendor/empty".to_string(), Reason::NestedRepo),
            ("vendor/full".to_string(), Reason::NestedRepo),
        ]
    );
    // 再拍一张仍然成功、结果一样（专用 index 里不能留下 gitlink）
    let again = s.snapshot("m").unwrap();
    assert_eq!(again.tree, snap.tree);
    assert_eq!(fingerprint(&root.join(".git")), before);
}

#[cfg(unix)]
#[test]
fn symlinks_are_not_followed() {
    let root = repo("s6");
    let outside = tmp("outside");
    write(&outside, "secret.txt", "OUTSIDE_MARKER\n");
    std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("link")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("dirlink")).unwrap();
    let s = shadow(&root);
    let snap = s.snapshot("m").unwrap();
    assert_eq!(files(&s, &snap), ["README.md", "dirlink", "link"]);
    let ls = git(
        &root,
        &[
            "--git-dir",
            s.dir().to_str().unwrap(),
            "ls-tree",
            "-r",
            &snap.tree,
        ],
    );
    assert_eq!(ls.matches("120000").count(), 2, "{ls}");
    assert!(!objects_contain(s.dir(), "OUTSIDE_MARKER"));
}

#[cfg(unix)]
#[test]
fn odd_file_names() {
    let root = repo("s7");
    let names = [
        "sp ace.txt",
        "-dash.txt",
        "quo\"te.txt",
        "new\nline.txt",
        "中文.txt",
    ];
    for n in names {
        write(&root, n, "x\n");
    }
    let s = shadow(&root);
    let snap = s.snapshot("m").unwrap();
    let got = files(&s, &snap);
    for n in names {
        assert!(got.contains(&n.to_string()), "{n:?} missing from {got:?}");
    }
}

#[test]
fn unborn_and_conflicted_repos() {
    // 还没有任何提交
    let root = tmp("s8");
    git(&root, &["init", "-q", "-b", "main"]);
    write(&root, "first.txt", "1\n");
    let s = shadow(&root);
    let snap = s.snapshot("m").unwrap();
    assert_eq!(files(&s, &snap), ["first.txt"]);
    // 合并冲突中
    let root = repo("s8b");
    write(&root, "c.txt", "base\n");
    commit_all(&root, "base");
    git(&root, &["checkout", "-q", "-b", "side"]);
    write(&root, "c.txt", "side\n");
    commit_all(&root, "side");
    git(&root, &["checkout", "-q", "main"]);
    write(&root, "c.txt", "main\n");
    commit_all(&root, "main");
    let _ = std::process::Command::new("git")
        .current_dir(&root)
        .args(["merge", "side"])
        .output()
        .unwrap();
    assert!(
        std::fs::read_to_string(root.join("c.txt"))
            .unwrap()
            .contains("<<<<<<<")
    );
    let s = shadow(&root);
    let snap = s.snapshot("m").unwrap();
    assert!(files(&s, &snap).contains(&"c.txt".to_string()));
}

#[cfg(unix)]
#[test]
fn local_repo_config_commands_never_run() {
    use std::os::unix::fs::PermissionsExt;
    let root = repo("s9");
    let marker = tmp("marker").join("ran");
    let script = tmp("hooks").join("fsmon.sh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let hooks = tmp("hookdir");
    for h in ["pre-commit", "post-index-change"] {
        std::fs::copy(&script, hooks.join(h)).unwrap();
    }
    git(
        &root,
        &["config", "core.fsmonitor", script.to_str().unwrap()],
    );
    git(
        &root,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );
    write(&root, "x.txt", "x\n");
    let s = shadow(&root);
    s.snapshot("m").unwrap();
    assert!(
        !marker.exists(),
        "a command from the repo's local config ran"
    );
}

#[test]
fn crlf_checkout_is_clean() {
    let root = repo("s10");
    git(&root, &["config", "core.autocrlf", "true"]);
    std::fs::write(root.join("crlf.txt"), "a\r\nb\r\n").unwrap();
    commit_all(&root, "crlf");
    let head_tree = git(&root, &["rev-parse", "HEAD^{tree}"]);
    let s = shadow(&root);
    let snap = s.snapshot("m").unwrap();
    assert_eq!(snap.tree, head_tree.trim());
}

#[test]
fn second_snapshot_is_incremental_and_deduplicated() {
    let root = repo("s11");
    let s = shadow(&root);
    let a = s.snapshot("m").unwrap();
    let b = s.snapshot("m").unwrap();
    assert_eq!(a.tree, b.tree);
    let blob = git(&root, &["rev-parse", "HEAD:README.md"]);
    let blob = blob.trim();
    let loose = s.dir().join("objects").join(&blob[..2]).join(&blob[2..]);
    assert!(!loose.exists(), "committed blob was copied into the shadow");
}

#[test]
fn concurrent_snapshots_do_not_corrupt() {
    let root = repo("s12");
    write(&root, "a.txt", "a\n");
    let s = shadow(&root);
    let handles: Vec<_> = (0..2)
        .map(|t| {
            let s = s.clone();
            let root = root.clone();
            std::thread::spawn(move || {
                for i in 0..5 {
                    write(&root, &format!("t{t}-{i}.txt"), "x\n");
                    s.snapshot("m").unwrap();
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    git(
        &root,
        &[
            "--git-dir",
            s.dir().to_str().unwrap(),
            "fsck",
            "--no-dangling",
        ],
    );
    let last = s.snapshot("m").unwrap();
    assert_eq!(files(&s, &last).len(), 12);
}

#[test]
fn negated_ignore_rules_do_not_leak_secrets() {
    // 审查 C2：`.gitignore` 里的 `!` 规则压过全局排除文件，不能让密钥因此进快照。
    let root = repo("r1");
    write(&root, ".gitignore", ".env*\n!.env.development\n");
    write(&root, ".env.development", "NEGATED_SECRET=1\n");
    write(&root, "certs/.gitignore", "!*.pem\n");
    write(&root, "certs/server.pem", "NEGATED_PEM\n");
    write(&root, ".ENV", "UPPER_SECRET=1\n");
    // 目录名匹配密钥模式：里面的文件也不捕获。
    write(&root, "keys/id_rsa.d/config", "DIR_SECRET=1\n");
    let s = shadow(&root);
    let snap = s.snapshot("m").unwrap();
    assert_eq!(
        files(&s, &snap),
        [".gitignore", "README.md", "certs/.gitignore"]
    );
    for needle in [
        "NEGATED_SECRET",
        "NEGATED_PEM",
        "UPPER_SECRET",
        "DIR_SECRET",
    ] {
        assert!(!objects_contain(s.dir(), needle), "{needle} leaked");
    }
    let got = reasons(&snap);
    for p in [
        ".env.development",
        "certs/server.pem",
        "keys/id_rsa.d/config",
    ] {
        assert!(
            got.contains(&(p.to_string(), Reason::Secret)),
            "{p} not reported: {got:?}"
        );
    }
    // 第二张仍然不带它们（它们不能留在专用 index 里）
    let again = s.snapshot("m").unwrap();
    assert_eq!(again.tree, snap.tree);
}

#[test]
fn deleted_force_tracked_file_does_not_break_snapshots() {
    // 审查 I1。
    let root = repo("r2");
    write(&root, ".gitignore", "build/\n");
    write(&root, "build/keep.txt", "k\n");
    git(&root, &["add", "-f", "build/keep.txt", ".gitignore"]);
    git(&root, &["commit", "-q", "-m", "forced"]);
    let s = shadow(&root);
    assert!(files(&s, &s.snapshot("m").unwrap()).contains(&"build/keep.txt".to_string()));
    std::fs::remove_file(root.join("build/keep.txt")).unwrap();
    let snap = s.snapshot("m").unwrap();
    assert_eq!(files(&s, &snap), [".gitignore", "README.md"]);
}

#[test]
fn stale_index_lock_is_cleared() {
    // 审查 I2：上一次快照中途崩溃留下 git 的 index 锁。
    let root = repo("r3");
    let s = shadow(&root);
    s.snapshot("m").unwrap();
    let lock = std::fs::read_dir(s.dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| {
            let n = p.file_name().unwrap().to_string_lossy().into_owned();
            n.starts_with("index-") && !n.ends_with(".lock")
        })
        .unwrap();
    std::fs::write(format!("{}.lock", lock.display()), "").unwrap();
    write(&root, "after.txt", "a\n");
    let snap = s.snapshot("m").unwrap();
    assert!(files(&s, &snap).contains(&"after.txt".to_string()));
}

#[test]
fn global_safecrlf_does_not_break_snapshots() {
    // 审查 I3。
    let g = berth_git::Git::probe().unwrap();
    if g.version() < (2, 32) {
        return;
    }
    let root = repo("r4");
    let cfg = tmp("r4-cfg").join("gitconfig");
    std::fs::write(&cfg, "[core]\n\tautocrlf = input\n\tsafecrlf = true\n").unwrap();
    let g = g
        .with_env("GIT_CONFIG_NOSYSTEM", "1")
        .with_env("GIT_CONFIG_GLOBAL", &cfg);
    git(&root, &["config", "--unset", "core.autocrlf"]);
    std::fs::write(root.join("crlf.txt"), "a\r\nb\r\n").unwrap();
    let wt = berth_git::locate(&g, &root).unwrap();
    let s = berth_git::Shadow::open(&g, &tmp("r4-data"), &wt).unwrap();
    let snap = s.snapshot("m").unwrap();
    assert!(files(&s, &snap).contains(&"crlf.txt".to_string()));
}
