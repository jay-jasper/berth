//! S3c：.worktreeinclude、共享目录。

mod common;
use common::*;

use std::path::PathBuf;

use berth_git::*;

fn main_with_ignored(name: &str) -> PathBuf {
    let root = repo(name);
    write(
        &root,
        ".gitignore",
        ".env\n*.local\nbuild/\n.cache/\nnot-included.txt\n",
    );
    write(&root, "tracked.local", "tracked\n");
    git(&root, &["add", "-f", ".gitignore", "tracked.local"]);
    git(&root, &["commit", "-q", "-m", "ignore"]);
    write(&root, ".env", "SECRET=1\n");
    write(&root, "dev.local", "d\n");
    write(&root, "build/out.bin", "b\n");
    write(&root, "not-included.txt", "n\n");
    write(&root, "untracked-not-ignored.local2", "u\n");
    root
}

#[test]
fn only_ignored_and_matching_files_are_planned() {
    let root = main_with_ignored("inc1");
    let g = isolated();
    assert_eq!(
        include_plan(&g, &root, &[]).unwrap(),
        IncludePlan::default(),
        "no list file"
    );
    write(&root, ".worktreeinclude", ".env\n*.local\n*.local2\n");
    let plan = include_plan(&g, &root, &[]).unwrap();
    let files: Vec<String> = plan.files.iter().map(|p| p.display().to_string()).collect();
    // .env 与 dev.local：被忽略且匹配；tracked.local 已跟踪；*.local2 没被忽略；build/ 不匹配
    assert_eq!(files, [".env", "dev.local"], "{files:?}");
    assert!(!plan.truncated);
    assert_eq!(plan.bytes, 9 + 2);
}

#[test]
fn negation_and_star() {
    let root = main_with_ignored("inc2");
    let g = isolated();
    // 否定模式：顶层的文件可以被排除掉
    write(&root, ".worktreeinclude", "*\n!*.txt\n!*.bin\n");
    let plan = include_plan(&g, &root, &[]).unwrap();
    let files: Vec<String> = plan.files.iter().map(|p| p.display().to_string()).collect();
    assert!(files.contains(&".env".to_string()));
    assert!(files.contains(&"dev.local".to_string()));
    assert!(
        !files.contains(&"not-included.txt".to_string()),
        "{files:?}"
    );
    // 目录整个被 `*` 匹配时，里面的文件不能再被否定模式找回（gitignore 的规则）
    assert!(files.contains(&"build/out.bin".to_string()), "{files:?}");
    assert!(
        !files
            .iter()
            .any(|f| f == "tracked.local" || f.ends_with(".local2"))
    );
}

#[test]
fn copy_does_not_overwrite() {
    let root = main_with_ignored("inc3");
    let g = isolated();
    write(&root, ".worktreeinclude", ".env\n*.local\n");
    let dst = default_worktree_path(&root, "c");
    add_worktree(&g, &root, &dst, "c", "main").unwrap();
    write(&dst, "dev.local", "mine\n");
    let plan = include_plan(&g, &root, &[]).unwrap();
    let mut seen = 0;
    let copied = copy_included(&root, &dst, &plan, &mut |n| seen = n).unwrap();
    assert_eq!(seen, 2);
    assert_eq!(copied, [PathBuf::from(".env")]);
    assert_eq!(
        std::fs::read_to_string(dst.join(".env")).unwrap(),
        "SECRET=1\n"
    );
    assert_eq!(
        std::fs::read_to_string(dst.join("dev.local")).unwrap(),
        "mine\n"
    );
}

#[test]
fn shared_dirs_are_linked_only_when_ignored() {
    let root = main_with_ignored("inc4");
    let g = isolated();
    write(&root, ".cache/model.bin", "m\n");
    write(&root, "src/lib.rs", "x\n");
    let dst = default_worktree_path(&root, "s");
    add_worktree(&g, &root, &dst, "s", "main").unwrap();
    assert!(link_shared(&g, &root, &dst, "missing").is_err());
    assert!(link_shared(&g, &root, &dst, "src").is_err(), "not ignored");
    assert!(link_shared(&g, &root, &dst, "../x").is_err());
    link_shared(&g, &root, &dst, ".cache").unwrap();
    assert_eq!(
        std::fs::read_to_string(dst.join(".cache/model.bin")).unwrap(),
        "m\n"
    );
    assert!(
        link_shared(&g, &root, &dst, ".cache").is_err(),
        "already there"
    );
}

/// `clone_dirs`：能写时复制就克隆，两边从此各是各的；不能就跳过并说明，什么也不留。
#[test]
fn clone_dirs_are_cloned_or_skipped() {
    let root = main_with_ignored("inc7");
    let g = isolated();
    write(
        &root,
        ".gitignore",
        ".env\n*.local\nbuild/\n.cache/\nnot-included.txt\nnode_modules/\n",
    );
    write(&root, "node_modules/a/index.js", "a\n");
    write(&root, "node_modules/b.json", "{}\n");
    write(&root, "src/x.rs", "x\n");
    let dst = default_worktree_path(&root, "c");
    add_worktree(&g, &root, &dst, "c", "main").unwrap();
    for bad in [
        "",
        "/abs",
        "../x",
        "a/../../b",
        "missing",
        ".",
        "./node_modules",
        "src",
    ] {
        assert!(clone_dir(&g, &root, &dst, bad).is_err(), "{bad}");
    }
    match clone_dir(&g, &root, &dst, "node_modules") {
        Ok(()) => {
            let read = |p: &str| std::fs::read_to_string(dst.join(p)).unwrap();
            assert_eq!(read("node_modules/a/index.js"), "a\n");
            write(&dst, "node_modules/b.json", "changed\n");
            let main = std::fs::read_to_string(root.join("node_modules/b.json")).unwrap();
            assert_eq!(main, "{}\n");
            let again = clone_dir(&g, &root, &dst, "node_modules").unwrap_err();
            assert!(again.contains("已经有了"));
        }
        // ext4（Linux CI）、Windows：跳过，不复制。
        Err(why) => {
            assert!(why.contains("没有克隆") && why.contains("setup"), "{why}");
            assert!(!dst.join("node_modules").exists());
            if cfg!(target_os = "macos") {
                panic!("APFS can clone: {why}");
            }
        }
    }
    // 克隆过来的目录里碰巧匹配 `.worktreeinclude` 的文件：不复制、删除时也不当成本地改动。
    write(&root, ".worktreeinclude", "*.local\n");
    write(&root, "node_modules/x/test.local", "t\n");
    let skip = ["node_modules".to_string()];
    let plan = include_plan(&g, &root, &skip).unwrap();
    assert!(
        plan.files.iter().all(|f| !f.starts_with("node_modules")),
        "{plan:?}"
    );
    write(&dst, "node_modules/x/test.local", "t\n");
    let empty = std::collections::BTreeMap::new();
    let local = changed_local_files(&g, &root, &dst, Some(&empty), 20, &skip).unwrap();
    assert!(
        local.iter().all(|f| !f.starts_with("node_modules")),
        "{local:?}"
    );
    // worktree 已经删了：不把它建回来。
    let gone = root.with_file_name("inc7-gone");
    let _ = std::fs::remove_dir_all(&gone);
    assert!(clone_dir(&g, &root, &gone, "node_modules").is_err());
    assert!(!gone.exists());
}

/// 提交进去的符号链接不能把读、写带出仓库。
#[cfg(unix)]
#[test]
fn symlinks_cannot_lead_outside() {
    use std::os::unix::fs::symlink;
    let root = main_with_ignored("inc6");
    let g = isolated();
    write(&root, ".gitignore", "x\nlink/\nnode_modules/\n");
    let outside = root.with_file_name("inc6-outside");
    let _ = std::fs::remove_dir_all(&outside);
    write(&outside, "keys/id", "secret\n");
    symlink(&outside, root.join("x")).unwrap();
    symlink(outside.join("keys"), root.join("link")).unwrap();
    write(&root, "node_modules/a.js", "a\n");
    let dst = root.with_file_name("inc6-wt");
    let _ = std::fs::remove_dir_all(&dst);
    std::fs::create_dir_all(&dst).unwrap();
    for dir in ["x/keys", "link"] {
        assert!(clone_dir(&g, &root, &dst, dir).is_err(), "{dir}");
        assert!(link_shared(&g, &root, &dst, dir).is_err(), "{dir}");
    }
    // 目标那一侧的路径上有符号链接：什么也不写到外面去。
    let elsewhere = root.with_file_name("inc6-elsewhere");
    let _ = std::fs::remove_dir_all(&elsewhere);
    std::fs::create_dir_all(&elsewhere).unwrap();
    write(&root, "deep/node_modules/a.js", "a\n");
    write(&root, ".gitignore", "deep/\n");
    symlink(&elsewhere, dst.join("deep")).unwrap();
    assert!(clone_dir(&g, &root, &dst, "deep/node_modules").is_err());
    assert!(link_shared(&g, &root, &dst, "deep/node_modules").is_err());
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
}

#[test]
fn capture_is_configurable() {
    let root = repo("cap1");
    write(&root, "cert.p12", "secret\n");
    write(&root, "big.txt", &"x".repeat(2000));
    let s = shadow(&root).with_capture(Capture {
        extra_secret_patterns: vec!["*.P12".into()],
        max_file: 1000,
    });
    let snap = s.snapshot("t").unwrap();
    let un: Vec<(String, Reason)> = snap
        .uncaptured
        .iter()
        .map(|u| (u.path.clone(), u.reason))
        .collect();
    assert!(un.contains(&("cert.p12".into(), Reason::Secret)), "{un:?}");
    assert!(un.contains(&("big.txt".into(), Reason::TooLarge)), "{un:?}");
}

#[test]
fn changed_local_files_are_reported() {
    // 审查 I4：worktree 里改过的、新加的本地文件（被忽略的）删除前要能列出来。
    let root = main_with_ignored("inc5");
    let g = isolated();
    write(&root, ".worktreeinclude", ".env*\n*.local\n");
    write(&root, ".gitignore", ".env*\n*.local\nbuild/\n");
    let dst = default_worktree_path(&root, "l");
    add_worktree(&g, &root, &dst, "l", "main").unwrap();
    let plan = include_plan(&g, &root, &[]).unwrap();
    let copied = copy_included(&root, &dst, &plan, &mut |_| {}).unwrap();
    let hashes = hash_files(&g, &dst, &copied).unwrap();
    assert_eq!(hashes.len(), copied.len());
    let baseline: std::collections::BTreeMap<String, String> = copied
        .iter()
        .map(|p| p.display().to_string())
        .zip(hashes)
        .collect();
    // 原样复制过来的：没有变化（两种比法都是）
    assert!(
        changed_local_files(&g, &root, &dst, Some(&baseline), 20, &[])
            .unwrap()
            .is_empty()
    );
    assert!(
        changed_local_files(&g, &root, &dst, None, 20, &[])
            .unwrap()
            .is_empty()
    );
    // 主 checkout 那边之后改了：这边没动过，不算（复核：不能让每次删除都要强制）
    write(&root, ".env", "SECRET=rotated-in-main\n");
    assert!(
        changed_local_files(&g, &root, &dst, Some(&baseline), 20, &[])
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        changed_local_files(&g, &root, &dst, None, 20, &[]).unwrap(),
        [".env"]
    );
    // 这边改过的、新加的
    write(&dst, ".env", "SECRET=changed-here\n");
    write(&dst, ".env.local", "new\n");
    // 不归 .worktreeinclude 管的被忽略文件（构建产物）不算
    write(&dst, "build/out.bin", "x\n");
    let changed = changed_local_files(&g, &root, &dst, Some(&baseline), 20, &[]).unwrap();
    assert_eq!(changed, [".env", ".env.local"], "{changed:?}");
    assert_eq!(
        changed_local_files(&g, &root, &dst, Some(&baseline), 1, &[])
            .unwrap()
            .len(),
        1
    );
    // 没有残留的临时文件
    assert!(!dst.join(".env.berth-copying").exists());
}
