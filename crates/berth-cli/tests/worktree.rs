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

/// 测试进程没有控制终端：让测试的 daemon 接受这样的批准（daemon 随第一条命令自动拉起，继承这个环境）。
fn berth(p: &Paths, args: &[&str]) -> std::process::Output {
    Command::new(berth_exe())
        .args(args)
        .envs(envs(p))
        .env("BERTH_APPROVE_WITHOUT_TTY", "1")
        .output()
        .unwrap()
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

    // 关掉、还能恢复的 pane：恢复得回来；再关掉，删 worktree 时一起结束（S5d）
    ok(berth(&p, &["pane", "close", id, "--undo"]));
    assert_eq!(ok(berth(&p, &["pane", "undo-close"])).trim(), id);
    ok(berth(&p, &["pane", "close", id, "--undo"]));

    // 强制：目录没了、分支还在、pane 关了
    ok(berth(&p, &["worktree", "rm", "feat/x", "--force"]));
    assert!(!berth(&p, &["pane", "undo-close"]).status.success());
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
            "'{}' worktree approve --yes > /dev/null 2>&1; echo $? > '{}'; sleep 30",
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
    ok(berth(
        &p,
        &["worktree", "approve", "--yes", "--repo", s(&root)],
    ));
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
    ok(berth(
        &p,
        &["worktree", "approve", "--yes", "--repo", s(&root)],
    ));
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
    ok(berth(
        &p,
        &["worktree", "approve", "--yes", "--repo", s(&root)],
    ));
    // 审查 I6：有未提交的改动时先拒绝，archive 不该已经跑过
    std::fs::write(path.join("wip.txt"), "wip\n").unwrap();
    let o = berth(&p, &["worktree", "rm", "a"]);
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(!path.parent().unwrap().join("archived.out").exists());
    std::fs::remove_file(path.join("wip.txt")).unwrap();
    ok(berth(&p, &["worktree", "rm", "a"]));
    assert!(!path.exists());
    assert!(path.parent().unwrap().join("archived.out").exists());
}

/// 放手的 worktree（ADE F4）删除时 archive 命令照样要批准：命令是删除时从仓库的 berth.toml 读的，
/// 拉下来的新内容不能借放手不声不响地跑。还没开过 pane 的 worktree 也能定档位。
#[test]
fn a_hands_off_worktree_still_needs_archive_approval() {
    let p = paths("wt4f");
    let _c = Cleanup(p.clone());
    let root = repo("4f");
    std::fs::write(
        root.join("berth.toml"),
        "[worktree]\narchive = [\"echo archived > ../free.out\"]\n",
    )
    .unwrap();
    let path = PathBuf::from(
        ok(berth(
            &p,
            &[
                "worktree",
                "new",
                "--branch",
                "f",
                "--repo",
                s(&root),
                "--wait",
            ],
        ))
        .trim(),
    );
    let wts: serde_json::Value = serde_json::from_str(&ok(berth(
        &p,
        &["worktree", "ls", "--json", "--repo", s(&root)],
    )))
    .unwrap();
    let id = wts["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["branch"] == "f")
        .and_then(|w| w["id"].as_str())
        .unwrap()
        .to_string();
    ok(berth(
        &p,
        &["workspace", "level", &format!("wt:{id}"), "free"],
    ));
    let o = berth(&p, &["worktree", "rm", "f"]);
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(path.exists());
    assert!(!path.parent().unwrap().join("free.out").exists());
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

fn rc_of(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap().trim().to_string()
}

#[test]
fn retry_never_runs_unapproved_commands() {
    // 审查 C1：setup 失败后把命令换掉再 retry，新命令没批准就不能跑；pane 里也不能替别的 worktree 重试。
    let p = paths("wt7");
    let _c = Cleanup(p.clone());
    let root = repo("7");
    std::fs::write(root.join("berth.toml"), "[worktree]\nsetup = [\"false\"]\n").unwrap();
    // 先建一个，让仓库被认识（命令没批准：停在等批准）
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
    let path = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
    ok(berth(
        &p,
        &["worktree", "approve", "--yes", "--repo", s(&root)],
    ));
    // 批准了的 `false` 跑了并失败
    wait_for("setup failed", 20, || {
        !by_branch(&worktrees(&p, &root), "a")["progress"]["error"]
            .as_str()
            .unwrap_or("")
            .is_empty()
    });
    std::fs::write(
        root.join("berth.toml"),
        "[worktree]\nsetup = [\"echo x > pwned.out\"]\n",
    )
    .unwrap();
    // 别的 worktree 的 pane 里重试：拒绝
    let rc = root.join("retry.rc.out");
    pane_in(
        &p,
        &root,
        &format!(
            "'{}' worktree retry a > /dev/null 2>&1; echo $? > '{}'; sleep 30",
            berth_exe(),
            rc.display()
        ),
    );
    wait_for("in-pane retry", 15, || rc.exists());
    assert_eq!(rc_of(&rc), "3");
    // 用户自己重试：回到等批准，新命令不跑
    let o = berth(&p, &["worktree", "retry", "a", "--wait"]);
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(err(&o).contains("pwned.out"), "{}", err(&o));
    std::thread::sleep(Duration::from_millis(700));
    assert!(!path.join("pwned.out").exists());
}

#[test]
fn default_tabs_run_the_text_that_was_approved() {
    // 审查 C2：setup 运行期间改了 berth.toml 并触发扫描，setup 结束后开的仍然是批准过的那条命令。
    let p = paths("wt8");
    let _c = Cleanup(p.clone());
    let root = repo("8");
    let toml = |tab: &str| {
        format!(
            "[worktree]\nsetup = [\"sleep 2\"]\n\n[[worktree.default_tabs]]\ntitle = \"dev\"\ncommand = \"{tab}\"\n"
        )
    };
    std::fs::write(root.join("berth.toml"), toml("echo ok > tab.out; sleep 30")).unwrap();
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
    let path = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
    ok(berth(
        &p,
        &["worktree", "approve", "--yes", "--repo", s(&root)],
    ));
    // setup（sleep 2）在跑：换掉默认 pane 的命令，并触发一次扫描
    std::thread::sleep(Duration::from_millis(600));
    std::fs::write(
        root.join("berth.toml"),
        toml("echo bad > pwned.out; sleep 30"),
    )
    .unwrap();
    worktrees(&p, &root);
    wait_for("approved tab ran", 20, || path.join("tab.out").exists());
    std::thread::sleep(Duration::from_millis(500));
    assert!(!path.join("pwned.out").exists());
}

#[test]
fn approval_covers_only_the_commands_that_were_shown() {
    // 审查 C3：用户看过的是旧命令；之后文件被改，按旧哈希的批准不会把新命令批准掉。
    use term_proto::msg::{WorktreeApprove, WorktreeRequest, request, response, worktree_request};
    let p = paths("wt9");
    let _c = Cleanup(p.clone());
    let root = repo("9");
    std::fs::write(
        root.join("berth.toml"),
        "[worktree]\nsetup = [\"echo one > one.out\"]\n",
    )
    .unwrap();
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
    let path = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
    let w = by_branch(&worktrees(&p, &root), "a");
    let old_hash = w["pending"][0]["hash"].as_str().unwrap().to_string();
    std::fs::write(
        root.join("berth.toml"),
        "[worktree]\nsetup = [\"echo two > two.out\"]\n",
    )
    .unwrap();
    let mut c =
        berth_client::client::Client::connect(&p, term_proto::msg::ClientKind::Cli).unwrap();
    let approve = |c: &mut berth_client::client::Client, hashes: Vec<String>| {
        c.request(
            request::Req::Worktree(WorktreeRequest {
                op: Some(worktree_request::Op::Approve(WorktreeApprove {
                    repo: root.display().to_string(),
                    hashes,
                    ..Default::default()
                })),
                from_pane: String::new(),
            }),
            Duration::from_secs(30),
        )
    };
    match approve(&mut c, vec![old_hash]).unwrap() {
        response::Resp::Worktree(r) => {
            assert!(r.message.contains("已批准 0 条"), "{}", r.message);
            assert!(r.commands.is_empty());
        }
        other => panic!("{other:?}"),
    }
    // 不带哈希的批准不接受
    assert!(approve(&mut c, vec![]).is_err());
    let listed = ok(berth(
        &p,
        &["worktree", "approve", "--list", "--repo", s(&root)],
    ));
    assert!(listed.contains("echo two > two.out"), "{listed}");
    std::thread::sleep(Duration::from_millis(700));
    assert!(!path.join("one.out").exists() && !path.join("two.out").exists());
}

#[test]
fn approval_needs_a_person_at_a_terminal() {
    // 审查 I1：pane 里放到后台、被过继给 init 的进程仍然算在 pane 里；没有控制终端的进程也不能批准
    //（这个测试的 daemon 没有设 BERTH_APPROVE_WITHOUT_TTY）。
    let p = paths("wt10");
    let _c = Cleanup(p.clone());
    let root = repo("10");
    std::fs::write(
        root.join("berth.toml"),
        "[worktree]\nsetup = [\"echo x > ran.out\"]\n",
    )
    .unwrap();
    let o = common::berth_strict(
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
    let path = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
    let rc = root.join("bg.rc.out");
    pane_in(
        &p,
        &root,
        &format!(
            "( ( '{}' worktree approve --yes > /dev/null 2>&1; echo $? > '{}' ) & ); sleep 30",
            berth_exe(),
            rc.display()
        ),
    );
    wait_for("background approve", 15, || rc.exists());
    assert_eq!(rc_of(&rc), "3");
    // 脱离终端的进程（setsid）
    let o = Command::new("perl")
        .args([
            "-MPOSIX",
            "-e",
            "POSIX::setsid(); exec @ARGV or exit 127",
            berth_exe(),
        ])
        .args(["worktree", "approve", "--yes", "--repo", s(&root)])
        .envs(envs(&p))
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(err(&o).contains("终端"), "{}", err(&o));
    std::thread::sleep(Duration::from_millis(500));
    assert!(!path.join("ran.out").exists());
    let w = by_branch(&worktrees(&p, &root), "a");
    assert_eq!(w["pending"].as_array().unwrap().len(), 1, "{w}");
}

#[test]
fn a_bare_name_is_a_branch_even_if_a_directory_has_that_name() {
    // 审查 I2：在 feat 里（当前目录有 docs/）说 `rm docs`，删的是叫 docs 的 worktree，不是当前这个。
    let p = paths("wt11");
    let _c = Cleanup(p.clone());
    let root = repo("11");
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(root.join("docs/guide.md"), "g\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "docs"]);
    let feat = PathBuf::from(
        ok(berth(
            &p,
            &[
                "worktree",
                "new",
                "--branch",
                "feat",
                "--repo",
                s(&root),
                "--wait",
            ],
        ))
        .trim(),
    );
    let docs = PathBuf::from(
        ok(berth(
            &p,
            &[
                "worktree",
                "new",
                "--branch",
                "docs",
                "--repo",
                s(&root),
                "--wait",
            ],
        ))
        .trim(),
    );
    assert!(feat.join("docs").is_dir());
    let o = Command::new(berth_exe())
        .args(["worktree", "rm", "docs"])
        .current_dir(&feat)
        .envs(envs(&p))
        .output()
        .unwrap();
    ok(o);
    assert!(
        feat.exists(),
        "the worktree we were standing in is untouched"
    );
    assert!(!docs.exists());
    // `.`：当前目录所在的 worktree
    let o = Command::new(berth_exe())
        .args(["worktree", "set", ".", "--status", "completed"])
        .current_dir(feat.join("docs"))
        .envs(envs(&p))
        .output()
        .unwrap();
    ok(o);
    assert_eq!(
        by_branch(&worktrees(&p, &root), "feat")["status"],
        "completed"
    );
}

fn shadow_indexes(p: &Paths) -> usize {
    let mut n = 0;
    let Ok(repos) = std::fs::read_dir(p.data_dir.join("shadow")) else {
        return 0;
    };
    for r in repos.flatten() {
        if let Ok(files) = std::fs::read_dir(r.path()) {
            n += files
                .flatten()
                .filter(|f| {
                    let name = f.file_name().to_string_lossy().into_owned();
                    name.starts_with("index-") && !name.contains('.')
                })
                .count();
        }
    }
    n
}

#[test]
fn a_failed_removal_keeps_review_data_and_local_edits_are_protected() {
    let p = paths("wt12");
    let _c = Cleanup(p.clone());
    let root = repo("12");
    let path = PathBuf::from(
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
    // 拍一次快照：影子仓库里有了这个 worktree 的 index
    ok(berth(&p, &["diff", "--worktree", "a", "--stat"]));
    let before = shadow_indexes(&p);
    assert!(before >= 1);
    // 审查 I3：删除失败（worktree 被锁住）时，影子数据还在
    git(&root, &["worktree", "lock", s(&path)]);
    let o = berth(&p, &["worktree", "rm", "a"]);
    assert!(!o.status.success(), "{o:?}");
    assert!(path.exists());
    assert_eq!(shadow_indexes(&p), before);
    git(&root, &["worktree", "unlock", s(&path)]);
    // 审查 I4：在这个 worktree 里改过的本地文件（被忽略的 .env）不会被悄悄删掉
    std::fs::write(path.join(".env"), "SECRET=edited\n").unwrap();
    let o = berth(&p, &["worktree", "rm", "a"]);
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(err(&o).contains(".env"), "{}", err(&o));
    assert!(path.join(".env").exists());
    // 不用 --force（那会连未提交的改动也不管）：单独说放弃本地文件
    ok(berth(&p, &["worktree", "rm", "a", "--discard-local"]));
    assert!(!path.exists());
    assert_eq!(
        shadow_indexes(&p),
        before - 1,
        "cleaned after a successful removal"
    );
}

#[test]
fn retry_refuses_while_a_step_is_running_and_metadata_survives_a_missing_dir() {
    let p = paths("wt13");
    let _c = Cleanup(p.clone());
    let root = repo("13");
    std::fs::write(
        root.join("berth.toml"),
        "[worktree]\nsetup = [\"sleep 3\"]\n",
    )
    .unwrap();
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
    let path = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
    ok(berth(
        &p,
        &["worktree", "approve", "--yes", "--repo", s(&root)],
    ));
    // 审查 I7：setup 还在跑，不能再起一个
    wait_for("setup running", 10, || {
        by_branch(&worktrees(&p, &root), "a")["progress"]["step"] == "运行 setup"
    });
    let o = berth(&p, &["worktree", "retry", "a"]);
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(err(&o).contains("进行中"), "{}", err(&o));
    wait_for("setup done", 20, || {
        by_branch(&worktrees(&p, &root), "a")["progress"].is_null()
    });
    // 审查 I8：目录暂时不在（git 还列着它）时，状态与备注不丢
    ok(berth(
        &p,
        &[
            "worktree",
            "set",
            "a",
            "--status",
            "in-review",
            "--comment",
            "keep",
        ],
    ));
    std::fs::remove_dir_all(&path).unwrap();
    let w = by_branch(&worktrees(&p, &root), "a");
    assert_eq!(
        (w["status"].as_str(), w["comment"].as_str()),
        (Some("in-review"), Some("keep")),
        "{w}"
    );
    // 标出来目录不在了；删除这条记录不需要 --force
    assert!(
        w["progress"]["error"]
            .as_str()
            .unwrap_or("")
            .contains("目录"),
        "{w}"
    );
    ok(berth(&p, &["worktree", "rm", "a"]));
    assert!(by_branch(&worktrees(&p, &root), "a").is_null());
}

#[test]
fn local_file_check_compares_with_what_was_copied() {
    // 复核：主 checkout 的 .env 之后改了，不该让没动过的 worktree 删不掉。
    let p = paths("wt14");
    let _c = Cleanup(p.clone());
    let root = repo("14");
    let path = PathBuf::from(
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
    std::fs::write(root.join(".env"), "SECRET=rotated-in-main\n").unwrap();
    ok(berth(&p, &["worktree", "rm", "a"]));
    assert!(!path.exists());
}

#[test]
fn a_pane_cannot_approve_through_a_new_terminal() {
    // 复核：`( script … & )` 换了终端又断了父进程链，但 berth 命令行如实上报自己在 pane 里。
    let p = paths("wt15");
    let _c = Cleanup(p.clone());
    let root = repo("15");
    std::fs::write(
        root.join("berth.toml"),
        "[worktree]\nsetup = [\"echo x > ran.out\"]\n",
    )
    .unwrap();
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
    let path = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
    let rc = root.join("script.rc.out");
    let inner = format!(
        "{} worktree approve --yes >/dev/null 2>&1; echo $? > {}",
        berth_exe(),
        rc.display()
    );
    let wrapped = if cfg!(target_os = "macos") {
        format!("( script -q /dev/null /bin/sh -c '{inner}' >/dev/null 2>&1 & ); sleep 30")
    } else {
        format!("( script -qc '{inner}' /dev/null >/dev/null 2>&1 & ); sleep 30")
    };
    pane_in(&p, &root, &wrapped);
    wait_for("approve through script", 20, || rc.exists());
    assert_eq!(rc_of(&rc), "3");
    std::thread::sleep(Duration::from_millis(500));
    assert!(!path.join("ran.out").exists());
    assert_eq!(
        by_branch(&worktrees(&p, &root), "a")["pending"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn setup_survives_a_daemon_restart() {
    // 复核：daemon 重启后 setup 的 pane 还在跑——不能再起一个；它跑完后新建照常收尾。
    let p = paths("wt16");
    let _c = Cleanup(p.clone());
    let root = repo("16");
    std::fs::write(
        root.join("berth.toml"),
        "[worktree]\nsetup = [\"sleep 4\"]\n\n[[worktree.default_tabs]]\ntitle = \"dev\"\ncommand = \"echo tab > tab.out; sleep 30\"\n",
    )
    .unwrap();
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
    let path = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
    ok(berth(
        &p,
        &["worktree", "approve", "--yes", "--repo", s(&root)],
    ));
    wait_for("setup running", 10, || {
        by_branch(&worktrees(&p, &root), "a")["progress"]["step"] == "运行 setup"
    });
    // 等「准备」pane 真的跑起来（刚进入这一步时它的进程还在启动）。
    wait_for("setup pane alive", 10, || {
        let ls: Value =
            serde_json::from_str(&ok(berth(&p, &["ls", "--json", "--worktree", "a"]))).unwrap();
        ls["panes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["alive"] == true)
    });
    ok(berth(&p, &["daemon", "stop"]));
    let o = berth(&p, &["worktree", "retry", "a"]);
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(err(&o).contains("进行中"), "{}", err(&o));
    // setup 跑完：默认 pane 打开，新建结束（没有重跑 setup）
    wait_for("default tab after restart", 30, || {
        path.join("tab.out").exists()
    });
    wait_for("creation finished", 20, || {
        by_branch(&worktrees(&p, &root), "a")["progress"].is_null()
    });
}

#[test]
fn remove_check_is_read_only_and_skip_ends_creation() {
    let p = paths("wt17");
    let _c = Cleanup(p.clone());
    let root = repo("17");
    std::fs::write(
        root.join("berth.toml"),
        "[worktree]\nsetup = [\"echo x > ran.out\"]\narchive = [\"echo bye > ../archived.out\"]\n",
    )
    .unwrap();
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
    let path = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
    // 不运行仓库命令，结束新建
    ok(berth(&p, &["worktree", "skip", "a"]));
    let w = by_branch(&worktrees(&p, &root), "a");
    assert!(
        w["progress"].is_null() && w["pending"].as_array().unwrap().is_empty(),
        "{w}"
    );
    std::thread::sleep(Duration::from_millis(500));
    assert!(!path.join("ran.out").exists());
    // 没有等着的命令时 skip 是冲突
    assert_eq!(berth(&p, &["worktree", "skip", "a"]).status.code(), Some(3));

    // rm --check：列出会丢的东西，什么都不动
    std::fs::write(path.join("wip.txt"), "wip\n").unwrap();
    std::fs::write(path.join(".env"), "SECRET=edited\n").unwrap();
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
            "sleep 30",
        ],
    ));
    let out = ok(berth(&p, &["worktree", "rm", "a", "--check"]));
    assert!(out.contains("wip.txt"), "{out}");
    assert!(out.contains(".env"), "{out}");
    assert!(out.contains("echo bye"), "{out}");
    assert!(out.contains("1 条还没批准"), "{out}");
    assert!(out.contains("会被关闭的 pane"), "{out}");
    assert!(out.contains("已经合进默认分支"), "{out}");
    assert!(path.join("wip.txt").exists());
    assert!(!path.parent().unwrap().join("archived.out").exists());
    let ls: Value =
        serde_json::from_str(&ok(berth(&p, &["ls", "--json", "--worktree", "a"]))).unwrap();
    assert_eq!(
        ls["panes"].as_array().unwrap().len(),
        1,
        "the pane is still there"
    );
    // 主 checkout 不能删，检查也不给
    assert!(
        !berth(&p, &["worktree", "rm", "main", "--check"])
            .status
            .success()
    );
}

#[test]
fn a_confirmed_removal_only_takes_what_the_user_saw() {
    // 审查 I3 / I4（窗口的删除确认走的协议）。
    use term_proto::msg::{WorktreeRemove, WorktreeRequest, request, response, worktree_request};
    let p = paths("wt18");
    let _c = Cleanup(p.clone());
    let root = repo("18");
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
    let mut c =
        berth_client::client::Client::connect(&p, term_proto::msg::ClientKind::Cli).unwrap();
    let remove = |c: &mut berth_client::client::Client, rm: WorktreeRemove| {
        c.request(
            request::Req::Worktree(WorktreeRequest {
                op: Some(worktree_request::Op::Remove(rm)),
                from_pane: String::new(),
            }),
            Duration::from_secs(60),
        )
    };
    // 用户确认时看到的是 wip.txt；之后又多了 new.rs：强制删除被拒，什么都没丢
    std::fs::write(a.join("wip.txt"), "wip\n").unwrap();
    std::fs::write(a.join("new.rs"), "fn main() {}\n").unwrap();
    let seen = |files: &[&str]| WorktreeRemove {
        id: "a".into(),
        force: true,
        confirmed: true,
        seen_dirty: files.iter().map(|f| f.to_string()).collect(),
        ..Default::default()
    };
    let e = remove(&mut c, seen(&["wip.txt"])).unwrap_err().to_string();
    assert!(e.contains("new.rs"), "{e}");
    assert!(a.join("new.rs").exists() && a.join("wip.txt").exists());
    // 两个都看到了：删除
    remove(&mut c, seen(&["wip.txt", "new.rs"])).unwrap();
    assert!(!a.exists());

    // 分支没合并：worktree 删了，分支没删，带着警告回来
    std::fs::write(b.join("x.txt"), "x\n").unwrap();
    git(&b, &["add", "x.txt"]);
    git(&b, &["commit", "-q", "-m", "x"]);
    let r = remove(
        &mut c,
        WorktreeRemove {
            id: "b".into(),
            delete_branch: true,
            confirmed: true,
            ..Default::default()
        },
    )
    .unwrap();
    match r {
        response::Resp::Worktree(r) => assert!(r.warning.contains("没删"), "{r:?}"),
        other => panic!("{other:?}"),
    }
    assert!(!b.exists());
    assert!(git(&root, &["branch", "--list", "b"]).contains('b'));
}
