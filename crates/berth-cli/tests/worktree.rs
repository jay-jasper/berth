//! `berth worktree` / `berth repo`（S3c 计划 1 Task 7）。pane 里用 sh 脚本，只在 Unix 上测。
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
    let d = std::env::temp_dir().join(format!("bwt{}{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(d.with_extension("worktrees"));
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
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
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// 一个有初始提交的仓库：忽略 `.env`，`.worktreeinclude` 带上它。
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
    std::fs::write(root.join(".gitignore"), ".env\n*.out\n").unwrap();
    std::fs::write(root.join(".worktreeinclude"), ".env\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "init"]);
    std::fs::write(root.join(".env"), "SECRET=1\n").unwrap();
    root
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn worktrees(p: &Paths, root: &Path) -> Vec<Value> {
    let out = ok(berth(p, &["worktree", "ls", "--json", "--repo", s(root)]));
    let v: Value = serde_json::from_str(&out).unwrap();
    v["worktrees"].as_array().unwrap().clone()
}

fn by_branch(list: &[Value], branch: &str) -> Value {
    list.iter()
        .find(|w| w["branch"] == branch)
        .cloned()
        .unwrap_or(Value::Null)
}

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn err(o: &std::process::Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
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

#[test]
fn new_list_pane_status_and_remove() {
    let p = paths("wt1");
    let _c = Cleanup(p.clone());
    let root = repo("1");
    let out = ok(berth(
        &p,
        &[
            "worktree",
            "new",
            "--branch",
            "feat/x",
            "--repo",
            s(&root),
            "--wait",
        ],
    ));
    let path = PathBuf::from(out.trim());
    assert!(path.ends_with("feat-x"), "{path:?}");
    assert!(path.join("README.md").exists());
    // .worktreeinclude：被忽略的 .env 带过来了
    assert_eq!(
        std::fs::read_to_string(path.join(".env")).unwrap(),
        "SECRET=1\n"
    );

    let list = worktrees(&p, &root);
    assert_eq!(list.len(), 2, "{list:?}");
    let w = by_branch(&list, "feat/x");
    assert_eq!(w["by_berth"], true);
    assert_eq!(w["status"], "todo");
    assert!(w["progress"].is_null(), "{w}");
    assert_eq!(by_branch(&list, "main")["main"], true);

    // 在这个 worktree 里开 pane：cwd 是它，归属是它
    let id = ok(berth(
        &p,
        &[
            "pane",
            "new",
            "--worktree",
            "feat/x",
            "--",
            "/bin/sh",
            "-c",
            "pwd > where.out; sleep 30",
        ],
    ));
    let id = id.trim();
    wait_for("pane cwd", 10, || path.join("where.out").exists());
    let wrote = std::fs::read_to_string(path.join("where.out")).unwrap();
    assert_eq!(
        Path::new(wrote.trim()).canonicalize().unwrap(),
        path.canonicalize().unwrap()
    );
    let ls: Value =
        serde_json::from_str(&ok(berth(&p, &["ls", "--json", "--worktree", "feat/x"]))).unwrap();
    let panes = ls["panes"].as_array().unwrap();
    assert_eq!(panes.len(), 1);
    assert_eq!(panes[0]["id"], id);
    assert_eq!(panes[0]["worktree"], w["id"]);

    // 状态与备注
    ok(berth(
        &p,
        &[
            "worktree",
            "set",
            "feat/x",
            "--status",
            "in-review",
            "--comment",
            "看一下",
        ],
    ));
    let w = by_branch(&worktrees(&p, &root), "feat/x");
    assert_eq!(
        (w["status"].as_str(), w["comment"].as_str()),
        (Some("in-review"), Some("看一下"))
    );
    assert!(
        !berth(&p, &["worktree", "set", "feat/x", "--status", "nope"])
            .status
            .success()
    );

    // 有未跟踪的文件：不删，列出来（被忽略的 where.out 不算）
    std::fs::write(path.join("notes.txt"), "mine\n").unwrap();
    let o = berth(&p, &["worktree", "rm", "feat/x"]);
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(err(&o).contains("notes.txt"), "{}", err(&o));
    assert!(path.exists());

    // 主 checkout 不能删
    assert!(!berth(&p, &["worktree", "rm", "main"]).status.success());

    // 强制：目录没了、分支还在、pane 关了
    ok(berth(&p, &["worktree", "rm", "feat/x", "--force"]));
    assert!(!path.exists());
    assert!(git(&root, &["branch", "--list", "feat/x"]).contains("feat/x"));
    assert_eq!(worktrees(&p, &root).len(), 1);
    let ls: Value = serde_json::from_str(&ok(berth(&p, &["ls", "--json"]))).unwrap();
    assert!(
        ls["panes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x["id"] != id)
    );
}

#[test]
fn branch_and_path_conflicts() {
    let p = paths("wt2");
    let _c = Cleanup(p.clone());
    let root = repo("2");
    ok(berth(
        &p,
        &[
            "worktree",
            "new",
            "--branch",
            "a",
            "--repo",
            s(&root),
            "--wait",
        ],
    ));
    // 分支已存在
    let o = berth(
        &p,
        &["worktree", "new", "--branch", "a", "--repo", s(&root)],
    );
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    // 路径已存在
    std::fs::create_dir_all(root.with_extension("worktrees").join("b")).unwrap();
    let o = berth(
        &p,
        &["worktree", "new", "--branch", "b", "--repo", s(&root)],
    );
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(
        git(&root, &["branch", "--list", "b"]).trim().is_empty(),
        "no branch left behind"
    );
    // 分支名不合法
    assert!(
        !berth(
            &p,
            &["worktree", "new", "--branch", "a..b", "--repo", s(&root)]
        )
        .status
        .success()
    );
    // 不是仓库
    let not = tmp("2-not");
    let o = berth(&p, &["worktree", "new", "--branch", "z", "--repo", s(&not)]);
    assert_eq!(o.status.code(), Some(4), "{o:?}");
    // 已合并的分支可以连同删除
    ok(berth(&p, &["worktree", "rm", "a", "--delete-branch"]));
    assert!(git(&root, &["branch", "--list", "a"]).trim().is_empty());
}

#[test]
fn repo_commands_need_approval() {
    let p = paths("wt3");
    let _c = Cleanup(p.clone());
    let root = repo("3");
    std::fs::write(
        root.join("berth.toml"),
        "[worktree]\nsetup = [\"echo ready > setup.out\"]\n\n[[worktree.default_tabs]]\ntitle = \"dev\"\ncommand = \"echo tab > tab.out; sleep 30\"\n",
    )
    .unwrap();
    // 没批准：worktree 建好了，但命令不运行
    let o = berth(
        &p,
        &[
            "worktree",
            "new",
            "--branch",
            "a",
            "--repo",
            s(&root),
            "--wait",
        ],
    );
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(err(&o).contains("echo ready > setup.out"), "{}", err(&o));
    let path = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
    assert!(path.join("README.md").exists());
    std::thread::sleep(Duration::from_millis(500));
    assert!(!path.join("setup.out").exists());
    let w = by_branch(&worktrees(&p, &root), "a");
    assert_eq!(w["pending"].as_array().unwrap().len(), 2, "{w}");

    let listed = ok(berth(
        &p,
        &["worktree", "approve", "--list", "--repo", s(&root)],
    ));
    assert!(
        listed.contains("[setup] echo ready > setup.out"),
        "{listed}"
    );
    assert!(listed.contains("[tab:dev]"), "{listed}");

    // agent（pane 里的程序）不能批准
    let rc = root.join("approve.rc.out");
    pane_in(
        &p,
        &root,
        &format!(
            "'{}' worktree approve > /dev/null 2>&1; echo $? > '{}'; sleep 30",
            berth_exe(),
            rc.display()
        ),
    );
    wait_for("in-pane approve", 15, || rc.exists());
    assert_eq!(std::fs::read_to_string(&rc).unwrap().trim(), "3");
    assert!(!path.join("setup.out").exists());

    // daemon 重启：停在半路的新建标成「被打断」，可以重试（还是要批准）
    ok(berth(&p, &["daemon", "stop"]));
    let w = by_branch(&worktrees(&p, &root), "a");
    assert!(
        w["progress"]["error"]
            .as_str()
            .unwrap_or("")
            .contains("被打断"),
        "{w}"
    );
    let o = berth(&p, &["worktree", "retry", "a", "--wait"]);
    assert_eq!(o.status.code(), Some(3), "{o:?}");

    // 用户批准：等着的 worktree 自己接着做
    ok(berth(&p, &["worktree", "approve", "--repo", s(&root)]));
    wait_for("setup ran", 20, || path.join("setup.out").exists());
    wait_for("default tab ran", 20, || path.join("tab.out").exists());
    wait_for("creation finished", 20, || {
        by_branch(&worktrees(&p, &root), "a")["progress"].is_null()
    });

    // 已批准的命令不再问
    ok(berth(
        &p,
        &[
            "worktree",
            "new",
            "--branch",
            "b",
            "--repo",
            s(&root),
            "--wait",
        ],
    ));
    // 命令改了：要重新批准
    std::fs::write(
        root.join("berth.toml"),
        "[worktree]\nsetup = [\"echo CHANGED > setup.out\"]\n",
    )
    .unwrap();
    let o = berth(
        &p,
        &[
            "worktree",
            "new",
            "--branch",
            "c",
            "--repo",
            s(&root),
            "--wait",
        ],
    );
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(err(&o).contains("CHANGED"));
    // --no-setup：不需要批准 setup
    ok(berth(
        &p,
        &[
            "worktree",
            "new",
            "--branch",
            "d",
            "--repo",
            s(&root),
            "--wait",
            "--no-setup",
        ],
    ));
}

#[test]
fn archive_gates_removal() {
    let p = paths("wt4");
    let _c = Cleanup(p.clone());
    let root = repo("4");
    std::fs::write(
        root.join("berth.toml"),
        "[worktree]\narchive = [\"echo bye; exit 7\"]\n",
    )
    .unwrap();
    let out = ok(berth(
        &p,
        &[
            "worktree",
            "new",
            "--branch",
            "a",
            "--repo",
            s(&root),
            "--wait",
        ],
    ));
    let path = PathBuf::from(out.trim());
    // 没批准：不跑、不删
    let o = berth(&p, &["worktree", "rm", "a"]);
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(err(&o).contains("批准"), "{}", err(&o));
    ok(berth(&p, &["worktree", "approve", "--repo", s(&root)]));
    // 批准了但失败：不删，带着输出
    let o = berth(&p, &["worktree", "rm", "a"]);
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(err(&o).contains("bye"), "{}", err(&o));
    assert!(path.exists());
    // 成功的 archive：删除
    std::fs::write(
        root.join("berth.toml"),
        "[worktree]\narchive = [\"echo archived > ../archived.out\"]\n",
    )
    .unwrap();
    ok(berth(&p, &["worktree", "approve", "--repo", s(&root)]));
    ok(berth(&p, &["worktree", "rm", "a"]));
    assert!(!path.exists());
    assert!(path.parent().unwrap().join("archived.out").exists());
}

#[test]
fn external_worktrees_repos_and_diff() {
    let p = paths("wt5");
    let _c = Cleanup(p.clone());
    let root = repo("5");
    let added = ok(berth(&p, &["repo", "add", s(&root)]));
    assert!(added.contains("已添加"), "{added}");
    assert!(ok(berth(&p, &["repo", "ls"])).contains(s(&root)));
    // 外面用 git 加的 worktree 也能看到
    let ext = tmp("5-ext").join("ext");
    git(&root, &["worktree", "add", "-q", "-b", "ext", s(&ext)]);
    let w = by_branch(&worktrees(&p, &root), "ext");
    assert_eq!(w["by_berth"], false, "{w}");
    // berth diff --worktree：看它未提交的改动
    std::fs::write(ext.join("README.md"), "changed\n").unwrap();
    let stat = ok(berth(&p, &["diff", "--worktree", "ext", "--stat"]));
    assert!(stat.contains("README.md"), "{stat}");
    // 外面删掉：列表里也没了
    git(&root, &["worktree", "remove", "--force", s(&ext)]);
    assert!(by_branch(&worktrees(&p, &root), "ext").is_null());
    // 不再显示这个仓库
    ok(berth(&p, &["repo", "rm", s(&root)]));
    assert!(!ok(berth(&p, &["repo", "ls"])).contains(s(&root)));
    assert!(
        root.join("README.md").exists(),
        "the repo itself is untouched"
    );
}

#[test]
fn panes_can_only_touch_their_own_worktree() {
    let p = paths("wt6");
    let _c = Cleanup(p.clone());
    let root = repo("6");
    let a = PathBuf::from(
        ok(berth(
            &p,
            &[
                "worktree",
                "new",
                "--branch",
                "a",
                "--repo",
                s(&root),
                "--wait",
            ],
        ))
        .trim(),
    );
    let b = PathBuf::from(
        ok(berth(
            &p,
            &[
                "worktree",
                "new",
                "--branch",
                "b",
                "--repo",
                s(&root),
                "--wait",
            ],
        ))
        .trim(),
    );
    let exe = berth_exe();
    // 在 a 的 pane 里：设自己的可以，设 b 的、删 b 的不行
    let script = format!(
        "'{exe}' worktree set a --status in-progress > /dev/null 2>&1; echo $? > own.out; \
         '{exe}' worktree set b --status completed > /dev/null 2>&1; echo $? > other.out; \
         '{exe}' worktree rm b --force > /dev/null 2>&1; echo $? > rm.out; sleep 30"
    );
    ok(berth(
        &p,
        &[
            "pane",
            "new",
            "--worktree",
            "a",
            "--",
            "/bin/sh",
            "-c",
            &script,
        ],
    ));
    wait_for("in-pane commands", 20, || a.join("rm.out").exists());
    let rc = |f: &str| {
        std::fs::read_to_string(a.join(f))
            .unwrap()
            .trim()
            .to_string()
    };
    assert_eq!(rc("own.out"), "0");
    assert_eq!(rc("other.out"), "3");
    assert_eq!(rc("rm.out"), "3");
    assert!(b.exists());
    let list = worktrees(&p, &root);
    assert_eq!(by_branch(&list, "a")["status"], "in-progress");
    assert_eq!(by_branch(&list, "b")["status"], "todo");
}
