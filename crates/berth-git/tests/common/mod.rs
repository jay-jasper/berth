//! 测试辅助：在临时目录里用真实的 git 建仓库。
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

static SEQ: AtomicU32 = AtomicU32::new(0);

/// 一个干净的临时目录（规范路径）。
pub fn tmp(name: &str) -> PathBuf {
    berth_git::testdirs::sweep_old();
    let d = std::env::temp_dir().join(format!(
        "bgit{}-{}-{name}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    plain(&d.canonicalize().unwrap())
}

/// Windows 上 canonicalize 给的 verbatim 前缀（`\\?\`）git 不认：去掉。
pub fn plain(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => p.to_path_buf(),
    }
}

/// 在 `dir` 里跑 git（隔离掉用户的全局与系统配置），失败就 panic；返回 stdout。
pub fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

pub fn write(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

pub fn commit_all(root: &Path, msg: &str) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", msg, "--allow-empty"]);
}

/// 一个有初始提交（`README.md`）的仓库，分支名 `main`。
pub fn repo(name: &str) -> PathBuf {
    let root = tmp(name);
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "core.autocrlf", "false"]);
    git(&root, &["config", "user.name", "t"]);
    git(&root, &["config", "user.email", "t@t"]);
    // git 在提交后会在后台跑自动维护，往 .git 里放临时锁文件：关掉，免得干扰「.git 没被动过」的对比。
    git(&root, &["config", "maintenance.auto", "false"]);
    git(&root, &["config", "gc.auto", "0"]);
    write(&root, "README.md", "hello\n");
    commit_all(&root, "init");
    root
}

/// `dir` 下每个文件的相对路径 → 内容哈希：证明用户的 `.git` 没被动过。
pub fn fingerprint(dir: &Path) -> BTreeMap<String, u64> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, u64>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                std::fs::read(&p).unwrap().hash(&mut h);
                out.insert(
                    p.strip_prefix(base).unwrap().to_string_lossy().into_owned(),
                    h.finish(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// 不读用户全局与系统配置的 git（测试结果不随机器的配置变）。
pub fn isolated() -> berth_git::Git {
    berth_git::Git::probe()
        .unwrap()
        .with_env("GIT_CONFIG_NOSYSTEM", "1")
        .with_env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
}

/// 给 `root` 开影子仓库（数据目录是另一个临时目录）。
pub fn shadow(root: &Path) -> berth_git::Shadow {
    let g = isolated();
    let wt = berth_git::locate(&g, root).unwrap();
    berth_git::Shadow::open(&g, &tmp("data"), &wt).unwrap()
}

/// 影子仓库能读到的所有对象（含 alternates）的内容里有没有 `needle`。
pub fn objects_contain(shadow_dir: &Path, needle: &str) -> bool {
    let o = Command::new("git")
        .arg("--git-dir")
        .arg(shadow_dir)
        .args(["cat-file", "--batch-all-objects", "--batch"])
        .output()
        .unwrap();
    assert!(o.status.success());
    o.stdout
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}
