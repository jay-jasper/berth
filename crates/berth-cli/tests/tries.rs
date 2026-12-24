//! 一题多做（ADE F3）：同一个需求交给两个假 agent，各在自己的 worktree 里改不同的文件；
//! 比较两份（文件数、加减行），跑检查命令，采用一份、删掉另一份。
#![cfg(unix)]

mod common;

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use common::*;

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// perl 假 agent：收到粘贴后写 `lines` 行到 `file`，报一轮结束。
fn agent(dir: &Path, name: &str, file: &str, lines: usize) -> Vec<String> {
    let berth = env!("CARGO_BIN_EXE_berth");
    let path = dir.join(format!("{name}.pl"));
    let src = format!(
        r#"$| = 1;
sub hk {{ system("'{berth}' hook $_[0] --agent claude </dev/null"); }}
print "\e[?2004h";
hk("UserPromptSubmit"); hk("Stop");
$/ = "\e[201~";
while (my $in = <STDIN>) {{
  open(my $f, '>', '{file}'); print $f "x\n" x {lines}; close($f);
  hk("UserPromptSubmit"); hk("Stop");
}}
"#
    );
    std::fs::write(&path, src).unwrap();
    vec![
        "/bin/sh".into(),
        "-c".into(),
        format!("exec perl '{}'", path.display()),
    ]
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
fn two_agents_try_the_same_thing_and_one_is_kept() {
    let base = std::env::temp_dir().join(format!("btries{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let repo = base.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);
    let d = start_daemon("tries");
    let p = d.paths.clone();
    let r = repo.to_str().unwrap();
    // 两个 agent 的命令用 JSON 写（每个是一串参数）。
    let one = serde_json::to_string(&agent(&base, "alpha", "one.txt", 1)).unwrap();
    let two = serde_json::to_string(&agent(&base, "beta", "two.txt", 3)).unwrap();
    let out = ok(berth(
        &p,
        &[
            "try",
            "start",
            "fix",
            "--repo",
            r,
            "--text",
            "make it work",
            "--agent",
            &one,
            "--agent",
            &two,
        ],
    ));
    assert_eq!(out.lines().count(), 2, "{out}");
    // 两份都改好了：比较里各自的文件数与加减行。
    let mut table = String::new();
    wait_for("both tries changed files", 60, || {
        table = ok(berth(&p, &["try", "ls", "fix", "--repo", r]));
        table.contains("+1") && table.contains("+3")
    });
    assert!(table.contains("alpha") && table.contains("beta"), "{table}");
    // 检查命令：在每份里跑，有 two.txt 的才通过。
    let checked = ok(berth(
        &p,
        &[
            "try", "check", "fix", "--repo", r, "--", "test", "-f", "two.txt",
        ],
    ));
    assert!(
        checked.contains("alpha") && checked.contains("beta"),
        "{checked}"
    );
    let line = |who: &str| {
        checked
            .lines()
            .find(|l| l.contains(who))
            .unwrap()
            .to_string()
    };
    assert!(
        line("beta").contains("ok") && !line("alpha").contains("ok"),
        "{checked}"
    );
    // 采用 beta：alpha 有没提交的改动，先拒绝；--force 才删掉它的 worktree 与分支。
    assert!(
        !berth(&p, &["try", "adopt", "fix", "beta", "--repo", r])
            .status
            .success()
    );
    ok(berth(
        &p,
        &["try", "adopt", "fix", "beta", "--force", "--repo", r],
    ));
    let left = ok(berth(&p, &["try", "ls", "fix", "--repo", r]));
    assert!(left.contains("beta") && !left.contains("alpha"), "{left}");
    let branches = String::from_utf8(
        Command::new("git")
            .args(["branch"])
            .current_dir(&repo)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert!(
        branches.contains("try-fix-beta") && !branches.contains("try-fix-alpha"),
        "{branches}"
    );
}
