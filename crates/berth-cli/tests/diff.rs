//! 回合边界接线与 `berth diff` / `berth turns`（S3a 计划 2 Task 3）。pane 里用 sh 脚本，只在 Unix 上测。
#![cfg(unix)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use berth_client::paths::Paths;
use common::*;
use serde_json::Value;

struct Cleanup(Paths);

impl Drop for Cleanup {
    fn drop(&mut self) {
        shutdown(&self.0);
    }
}

fn berth_exe() -> &'static str {
    env!("CARGO_BIN_EXE_berth")
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bdiff{}{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

fn repo(name: &str) -> PathBuf {
    let root = tmp(name);
    git(&root, &["init", "-q", "-b", "main"]);
    for (k, v) in [
        ("user.name", "t"),
        ("user.email", "t@t"),
        ("gc.auto", "0"),
        ("maintenance.auto", "false"),
    ] {
        git(&root, &["config", k, v]);
    }
    std::fs::write(root.join("README.md"), "hello\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "init"]);
    root
}

/// 在 `cwd` 里开一个跑 `script` 的 pane。
fn pane_in(p: &Paths, cwd: &Path, script: &str) -> String {
    let o = Command::new(berth_exe())
        .args(["pane", "new", "--cwd"])
        .arg(cwd)
        .args(["--", "/bin/sh", "-c", script])
        .envs(envs(p))
        .output()
        .unwrap();
    ok(o).trim().to_string()
}

fn one_turn_script(extra: &str) -> String {
    let b = berth_exe();
    format!(
        "'{b}' hook UserPromptSubmit --agent claude </dev/null; echo \"$?\" > hook.rc; echo changed > f.txt; {extra}'{b}' hook Stop --agent claude </dev/null; sleep 30"
    )
}

fn turns(p: &Paths, args: &[&str]) -> Vec<Value> {
    let mut a = vec!["turns", "--json"];
    a.extend_from_slice(args);
    let v: Value = serde_json::from_str(&ok(berth(p, &a))).unwrap();
    v["turns"].as_array().unwrap().clone()
}

fn wait_closed_turn(p: &Paths, id: &str, secs: u64) -> Vec<Value> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let t = turns(p, &["--pane", id]);
        if t.iter().any(|x| x["open"] == false) {
            return t;
        }
        assert!(Instant::now() < deadline, "no closed turn: {t:?}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
fn turn_diff_end_to_end() {
    let p = paths("df1");
    let _c = Cleanup(p.clone());
    let root = repo("1");
    let id = pane_in(&p, &root, &one_turn_script(""));
    let t = wait_closed_turn(&p, &id, 45);
    assert_eq!(t.len(), 1);
    assert_eq!(
        (t[0]["n"].as_u64(), t[0]["files_changed"].as_u64()),
        (Some(1), Some(2))
    );
    let v: Value =
        serde_json::from_str(&ok(berth(&p, &["diff", "--pane", &id, "--json"]))).unwrap();
    let files: Vec<&str> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(files, ["f.txt", "hook.rc"]);
    assert_eq!(v["turn"], 1);
    assert_eq!(v["files"][0]["status"], "added");
    let text = ok(berth(&p, &["diff", "--pane", &id]));
    let first = text.lines().next().unwrap();
    assert!(first.contains("本轮（第 1 轮）期间工作区的变化"), "{first}");
    assert!(text.contains("+changed"), "{text}");
    let stat = ok(berth(&p, &["diff", "--pane", &id, "--stat"]));
    assert!(stat.contains("+1 -0 f.txt"), "{stat}");
    assert_eq!(
        std::fs::read_to_string(root.join("hook.rc"))
            .unwrap()
            .trim(),
        "0"
    );
    // 按轮标注：这一轮写的行，与之后用户自己加的行。
    let file = root.join("f.txt");
    std::fs::write(&file, "changed\nmine\n").unwrap();
    let f = file.to_str().unwrap();
    let v: Value = serde_json::from_str(&ok(berth(
        &p,
        &["review", "blame", f, "--pane", &id, "--json"],
    )))
    .unwrap();
    assert_eq!(v["lines"], serde_json::json!([1, 0]));
    let text = ok(berth(&p, &["review", "blame", f, "--pane", &id]));
    assert!(
        text.lines().next().unwrap().contains("#1") && text.contains("mine"),
        "{text}"
    );
    // 不在 worktree 里的不标。
    assert!(
        !berth(&p, &["review", "blame", "/etc/hosts", "--pane", &id])
            .status
            .success()
    );
}

#[test]
fn uncommitted_from_cwd() {
    let p = paths("df2");
    let _c = Cleanup(p.clone());
    let root = repo("2");
    std::fs::write(root.join("wip.txt"), "w\n").unwrap();
    let run = |args: &[&str]| {
        Command::new(berth_exe())
            .args(args)
            .current_dir(&root)
            .envs(envs(&p))
            .env_remove("BERTH_PANE_ID")
            .output()
            .unwrap()
    };
    let out = ok(run(&["diff", "--uncommitted", "--stat"]));
    assert!(
        out.lines().next().unwrap().contains("未提交的改动"),
        "{out}"
    );
    assert!(out.contains("+1 -0 wip.txt"), "{out}");
    let out = ok(run(&["diff", "--base", "main", "--stat"]));
    assert!(
        out.lines().next().unwrap().contains("相对 main 的改动"),
        "{out}"
    );
    // 回合类的请求要 pane
    assert_eq!(run(&["diff"]).status.code(), Some(2));
    assert_eq!(run(&["turns"]).status.code(), Some(2));
}

#[test]
fn outside_a_repo_is_reported() {
    let p = paths("df3");
    let _c = Cleanup(p.clone());
    let dir = tmp("3");
    let id = pane_in(&p, &dir, &one_turn_script(""));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !dir.join("f.txt").exists() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(
        std::fs::read_to_string(dir.join("hook.rc")).unwrap().trim(),
        "0"
    );
    let o = berth(&p, &["diff", "--pane", &id]);
    assert_eq!(o.status.code(), Some(4), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("不在 git 仓库里"),
        "{o:?}"
    );
}

#[test]
fn slow_snapshot_does_not_block_the_hook() {
    use std::os::unix::fs::PermissionsExt;
    let slow = tmp("4bin").join("slow-git");
    std::fs::write(&slow, "#!/bin/sh\nsleep 0.4\nexec git \"$@\"\n").unwrap();
    std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut daemon = start_daemon_with("df4", &[("BERTH_GIT_EXE", slow.to_str().unwrap())]);
    let p = daemon.paths.clone();
    let c = Cleanup(p.clone());
    let root = repo("4");
    let b = berth_exe();
    let script = format!(
        "s=$(date +%s); '{b}' hook UserPromptSubmit --agent claude </dev/null; e=$(date +%s); echo $((e-s)) > ../elapsed-{pid}; echo changed > f.txt; sleep 8; '{b}' hook Stop --agent claude </dev/null; sleep 60",
        pid = std::process::id()
    );
    let id = pane_in(&p, &root, &script);
    let elapsed_file = root
        .parent()
        .unwrap()
        .join(format!("elapsed-{}", std::process::id()));
    let deadline = Instant::now() + Duration::from_secs(15);
    while !elapsed_file.exists() {
        assert!(Instant::now() < deadline, "hook never returned");
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(200));
    let elapsed: u64 = std::fs::read_to_string(&elapsed_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(elapsed <= 3, "hook took {elapsed}s");
    let t = wait_closed_turn(&p, &id, 90);
    assert_eq!(t[0]["low_precision"], true, "{t:?}");
    drop(c);
    daemon.kill();
}

#[test]
fn daemon_restart_keeps_turns() {
    let p = paths("df5");
    let _c = Cleanup(p.clone());
    let root = repo("5");
    let id = pane_in(&p, &root, &one_turn_script(""));
    wait_closed_turn(&p, &id, 45);
    ok(berth(&p, &["daemon", "stop"]));
    let t = turns(&p, &["--pane", &id, "--dir", root.to_str().unwrap()]);
    assert_eq!(t.len(), 1, "{t:?}");
    assert_eq!(t[0]["open"], false);
}

#[test]
fn uncommitted_inside_a_pane_uses_the_current_directory() {
    // 审查 I1：pane 里有 BERTH_PANE_ID，但 --uncommitted 看的是当前目录的仓库。
    let p = paths("df6");
    let _c = Cleanup(p.clone());
    let a = repo("6a");
    let b = repo("6b");
    let id = pane_in(&p, &a, &one_turn_script(""));
    wait_closed_turn(&p, &id, 45);
    std::fs::write(b.join("in-b.txt"), "b\n").unwrap();
    let o = Command::new(berth_exe())
        .args(["diff", "--uncommitted", "--stat"])
        .current_dir(&b)
        .envs(envs(&p))
        .env("BERTH_PANE_ID", &id)
        .output()
        .unwrap();
    let out = ok(o);
    assert!(out.contains("in-b.txt") && !out.contains("f.txt"), "{out}");
    // 相对的 --dir 按命令行的当前目录解析
    let o = Command::new(berth_exe())
        .args(["diff", "--uncommitted", "--stat", "--dir", "."])
        .current_dir(&b)
        .envs(envs(&p))
        .env_remove("BERTH_PANE_ID")
        .output()
        .unwrap();
    assert!(ok(o).contains("in-b.txt"));
}
