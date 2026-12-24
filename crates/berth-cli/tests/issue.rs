//! 从 issue 开工（ADE F2）：daemon 问一个假的 `gh`（`BERTH_GH`）；`berth issue start` 建 worktree、起 agent、
//! 等 agent 空闲把 issue 交给它（标明是 issue 里的外来内容、开 PR 时写 Closes #编号）。
#![cfg(unix)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use common::*;

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(150));
    }
}

const GH: &str = r#"#!/bin/sh
case "$1 $2" in
  "issue list") echo '[{"number":7,"title":"Crash on empty input","labels":[{"name":"bug"}],"url":"https://github.com/o/r/issues/7"}]' ;;
  "issue view") echo '{"number":7,"title":"Crash on empty input","body":"Steps: run with no args.","labels":[{"name":"bug"}],"url":"https://github.com/o/r/issues/7","comments":[{"author":{"login":"bob"},"body":"Same here"}]}' ;;
  *) echo "unexpected: $*" >&2; exit 1 ;;
esac
"#;

/// perl 假 agent：开括号粘贴，报一轮结束；收到的粘贴写进当前目录的 `got.log`。
fn agent(dir: &Path) -> String {
    let berth = env!("CARGO_BIN_EXE_berth");
    let file = dir.join("agent.pl");
    let src = format!(
        r#"$| = 1;
sub hk {{ system("'{berth}' hook $_[0] --agent claude </dev/null"); }}
print "\e[?2004h";
hk("UserPromptSubmit"); hk("Stop");
$/ = "\e[201~";
while (my $in = <STDIN>) {{ open(my $log, '>>', 'got.log'); print $log $in; close($log); hk("UserPromptSubmit"); hk("Stop"); }}
"#
    );
    std::fs::write(&file, src).unwrap();
    format!("exec perl '{}'", file.display())
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

#[test]
fn an_issue_becomes_a_worktree_with_an_agent() {
    let base = std::env::temp_dir().join(format!("bissue{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let gh = base.join("gh");
    std::fs::write(&gh, GH).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let repo = base.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);
    let d = start_daemon_with("issue", &[("BERTH_GH", gh.to_str().unwrap())]);
    let p = d.paths.clone();

    let list = ok(berth(
        &p,
        &["issue", "ls", "--repo", repo.to_str().unwrap()],
    ));
    assert!(
        list.contains("#7") && list.contains("Crash on empty input"),
        "{list}"
    );

    let script = agent(&base);
    let out = ok(berth(
        &p,
        &[
            "issue",
            "start",
            "7",
            "--repo",
            repo.to_str().unwrap(),
            "--",
            "/bin/sh",
            "-c",
            &script,
        ],
    ));
    // 打印 worktree 的路径与 pane。
    let path = PathBuf::from(out.lines().next().unwrap().trim());
    assert!(path.to_string_lossy().contains("issue-7"), "{out}");
    let log = path.join("got.log");
    wait_for("the issue handed to the agent", 40, || {
        std::fs::read_to_string(&log).is_ok_and(|t| t.contains("Crash on empty input"))
    });
    let got = std::fs::read_to_string(&log).unwrap();
    assert!(
        got.contains("Steps: run with no args.") && got.contains("Closes #7"),
        "{got}"
    );
    // issue 记在 worktree 上。
    let wts = ok(berth(
        &p,
        &["worktree", "ls", "--repo", repo.to_str().unwrap()],
    ));
    assert!(wts.contains("#7"), "{wts}");
}
