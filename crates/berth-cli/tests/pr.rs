//! worktree 的 PR（S6d 计划 2）：daemon 问一个假的 `gh`（`BERTH_GH`），不连真的 GitHub。
#![cfg(unix)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use berth_client::client::Client;
use common::*;
use term_proto::msg::ClientKind;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bpr{}{name}", std::process::id()));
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
    assert!(o.status.success(), "git {args:?}");
}

/// 假的 `gh`：`auth status` 成功；`pr view` 在 `main` 分支上给一个 PR，记下每次调用。
fn fake_gh(dir: &Path) -> PathBuf {
    let gh = dir.join("gh");
    let log = dir.join("calls");
    let json = r#"{"number":12,"state":"OPEN","isDraft":false,"url":"https://github.com/o/r/pull/12","statusCheckRollup":[{"__typename":"CheckRun","name":"test","status":"COMPLETED","conclusion":"FAILURE"},{"__typename":"CheckRun","name":"lint","status":"COMPLETED","conclusion":"SUCCESS"}]}"#;
    std::fs::write(
        &gh,
        format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$1 $2\" in\n  'auth status') exit 0 ;;\n  'pr view') echo '{json}' ;;\n  *) exit 1 ;;\nesac\n",
            log.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    gh
}

#[test]
fn a_worktree_shows_its_pr() {
    let root = tmp("repo");
    git(&root, &["init", "-q", "-b", "main"]);
    git(
        &root,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    );
    let bin = tmp("bin");
    let gh = fake_gh(&bin);
    let d = start_daemon_with("pr", &[("BERTH_GH", gh.to_str().unwrap())]);
    ok(berth(&d.paths, &["repo", "add", root.to_str().unwrap()]));
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    c.wait(Duration::from_secs(40), |s| {
        s.worktrees
            .iter()
            .any(|w| w.pr.as_ref().is_some_and(|p| p.number == 12))
    })
    .unwrap_or_else(|e| panic!("no PR shown: {e:?}"));
    let pr = c
        .snapshot()
        .worktrees
        .iter()
        .find_map(|w| w.pr.clone())
        .unwrap();
    assert_eq!((pr.passed, pr.failed, pr.pending), (1, 1, 0));
    assert_eq!(pr.failed_names, ["test"]);
    // 问的是那个 worktree 里的分支（`gh pr view` 不带编号）。
    let calls = std::fs::read_to_string(bin.join("calls")).unwrap();
    assert!(
        calls.lines().any(|l| l.starts_with("pr view --json")),
        "{calls}"
    );
    let start = Instant::now();
    // 刚问过：60 秒内不再问（窗口没开时 5 分钟）。
    std::thread::sleep(Duration::from_secs(16).saturating_sub(start.elapsed()));
    let again = std::fs::read_to_string(bin.join("calls")).unwrap();
    assert_eq!(
        again.lines().filter(|l| l.starts_with("pr view")).count(),
        calls.lines().filter(|l| l.starts_with("pr view")).count(),
        "asked again too soon: {again}"
    );
    // 分离 HEAD：旧分支的 PR 撤掉（终审 I2）。`worktree ls` 会重新扫一遍。
    git(&root, &["checkout", "-q", "--detach"]);
    ok(berth(
        &d.paths,
        &["worktree", "ls", "--repo", root.to_str().unwrap()],
    ));
    c.wait(Duration::from_secs(20), |s| {
        s.worktrees.iter().all(|w| w.pr.is_none())
    })
    .unwrap_or_else(|e| panic!("PR of the old branch kept: {e:?}"));
    drop(c);
    drop(d);
}
