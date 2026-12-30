//! 批注回传与按块回滚，`berth review`（S3b 计划 1 Task 4）。pane 里用 sh 脚本，只在 Unix 上测。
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
    let d = std::env::temp_dir().join(format!("brvw{}{name}", std::process::id()));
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
    std::fs::write(root.join("f.txt"), "one\ntwo\nthree\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "init"]);
    root
}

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

fn hook(event: &str) -> String {
    format!("'{}' hook {event} --agent claude </dev/null", berth_exe())
}

fn status(p: &Paths, id: &str) -> Value {
    let v: Value = serde_json::from_str(&ok(berth(p, &["ls", "--json"]))).unwrap();
    v["panes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == id)
        .map(|x| x["status"].clone())
        .unwrap_or(Value::Null)
}

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// 一个像真 agent 一样占着前台的假 agent（perl 程序，不是 shell）：按顺序执行 `steps`。
fn perl_agent(name: &str, steps: &[&str]) -> String {
    let file = tmp(&format!("{name}-agent")).join("agent.pl");
    let mut src = format!(
        "$| = 1;\nsub hk {{ system(\"'{}' hook $_[0] --agent claude </dev/null\"); }}\n",
        berth_exe()
    );
    for s in steps {
        src.push_str(s);
        src.push('\n');
    }
    std::fs::write(&file, src).unwrap();
    format!("exec perl '{}'", file.display())
}

const BRACKETED: &str = r#"print "\e[?2004h";"#;
const CAT_TO_FILE: &str = r#"open(STDOUT, '>', 'received.txt'); exec('cat');"#;

fn ls(p: &Paths, id: &str) -> Value {
    serde_json::from_str(&ok(berth(p, &["review", "ls", "--json", "--pane", id]))).unwrap()
}

/// 假 agent：开括号粘贴、一轮结束（状态 done），然后把收到的输入写进 received.txt。
fn fake_agent(before_stop: &str) -> String {
    format!(
        // exec：让「假 agent」自己成为前台进程（真 agent 也是被 shell 放到前台的）。
        "printf '\\033[?2004h'; {}; {before_stop}{}; exec cat > received.txt",
        hook("UserPromptSubmit"),
        hook("Stop")
    )
}

#[test]
fn send_reaches_the_agent() {
    let p = paths("rv1");
    let _c = Cleanup(p.clone());
    let root = repo("1");
    let id = pane_in(&p, &root, &fake_agent(""));
    wait_for("done state", 15, || status(&p, &id)["state"] == "done");
    ok(berth(
        &p,
        &[
            "review",
            "annotate",
            "--pane",
            &id,
            "--file",
            "README.md",
            "--line",
            "1",
            "--text",
            "改掉\"hello\"",
        ],
    ));
    let v = ls(&p, &id);
    assert_eq!(v["annotations"][0]["state"], "draft");
    assert_eq!(v["annotations"][0]["snippet"], "hello");
    let out = ok(berth(&p, &["review", "send", "--pane", &id]));
    assert!(out.contains("已发送"), "{out}");
    let received = root.join("received.txt");
    wait_for("delivery", 10, || {
        std::fs::read_to_string(&received).is_ok_and(|t| t.contains("\x1b[201~"))
    });
    let text = std::fs::read_to_string(&received).unwrap();
    assert!(text.contains("\x1b[200~"), "{text:?}");
    assert!(
        text.contains("User comment: \"改掉\\\"hello\\\"\""),
        "{text:?}"
    );
    assert!(
        text.contains("\x1b[201~\n"),
        "submitted with Enter: {text:?}"
    );
    assert_eq!(ls(&p, &id)["annotations"][0]["state"], "sent");
}

#[test]
fn send_is_refused_without_an_agent() {
    let p = paths("rv2");
    let _c = Cleanup(p.clone());
    let root = repo("2");
    let id = pane_in(&p, &root, "sleep 30");
    ok(berth(
        &p,
        &[
            "review",
            "annotate",
            "--pane",
            &id,
            "--file",
            "README.md",
            "--whole-file",
            "--text",
            "x",
        ],
    ));
    let o = berth(&p, &["review", "send", "--pane", &id]);
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("没有检测到 agent"),
        "{o:?}"
    );
}

#[test]
fn send_is_refused_without_bracketed_paste() {
    let p = paths("rv3");
    let _c = Cleanup(p.clone());
    let root = repo("3");
    let agent = perl_agent(
        "3",
        &[r#"hk("UserPromptSubmit");"#, r#"hk("Stop");"#, "sleep 30;"],
    );
    let id = pane_in(&p, &root, &agent);
    wait_for("done state", 15, || status(&p, &id)["state"] == "done");
    ok(berth(
        &p,
        &[
            "review",
            "annotate",
            "--pane",
            &id,
            "--file",
            "README.md",
            "--line",
            "1",
            "--text",
            "x",
        ],
    ));
    let o = berth(&p, &["review", "send", "--pane", &id]);
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("括号粘贴"),
        "{o:?}"
    );
}

#[test]
fn queued_send_waits_for_idle() {
    let p = paths("rv4");
    let _c = Cleanup(p.clone());
    let root = repo("4");
    let agent = perl_agent(
        "4",
        &[
            BRACKETED,
            r#"hk("UserPromptSubmit");"#,
            r#"select(undef, undef, undef, 0.2) until -e "go";"#,
            r#"hk("Stop");"#,
            CAT_TO_FILE,
        ],
    );
    let id = pane_in(&p, &root, &agent);
    wait_for("working state", 15, || {
        status(&p, &id)["state"] == "working"
    });
    ok(berth(
        &p,
        &[
            "review",
            "annotate",
            "--pane",
            &id,
            "--file",
            "README.md",
            "--line",
            "1",
            "--text",
            "等你",
        ],
    ));
    let out = ok(berth(&p, &["review", "send", "--pane", &id]));
    assert!(out.contains("已排队"), "{out}");
    assert_eq!(ls(&p, &id)["pending_send"], true);
    std::fs::write(root.join("go"), "").unwrap();
    let received = root.join("received.txt");
    wait_for("queued delivery", 15, || {
        std::fs::read_to_string(&received).is_ok_and(|t| t.contains("等你"))
    });
    wait_for("marked sent", 10, || {
        ls(&p, &id)["annotations"][0]["state"] == "sent"
    });
    assert_eq!(ls(&p, &id)["pending_send"], false);
}

#[test]
fn queued_send_is_dropped_when_pane_exits() {
    let p = paths("rv5");
    let _c = Cleanup(p.clone());
    let root = repo("5");
    let agent = perl_agent("5", &[BRACKETED, r#"hk("UserPromptSubmit");"#, "sleep 3;"]);
    let id = pane_in(&p, &root, &agent);
    wait_for("working state", 15, || {
        status(&p, &id)["state"] == "working"
    });
    ok(berth(
        &p,
        &[
            "review",
            "annotate",
            "--pane",
            &id,
            "--file",
            "README.md",
            "--line",
            "1",
            "--text",
            "x",
        ],
    ));
    assert!(ok(berth(&p, &["review", "send", "--pane", &id])).contains("已排队"));
    // pane 退出：排队取消，批注仍是草稿
    wait_for("pane exit", 15, || {
        let v: Value = serde_json::from_str(&ok(berth(&p, &["ls", "--json"]))).unwrap();
        v["panes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["id"] == id && x["alive"] == false)
    });
    let v: Value = serde_json::from_str(&ok(berth(
        &p,
        &[
            "review",
            "ls",
            "--json",
            "--pane",
            &id,
            "--dir",
            root.to_str().unwrap(),
        ],
    )))
    .unwrap();
    assert_eq!(v["annotations"][0]["state"], "draft");
    assert_eq!(v["pending_send"], false);
}

#[test]
fn cancel_send() {
    let p = paths("rv6");
    let _c = Cleanup(p.clone());
    let root = repo("6");
    let agent = perl_agent("6", &[BRACKETED, r#"hk("UserPromptSubmit");"#, "sleep 30;"]);
    let id = pane_in(&p, &root, &agent);
    wait_for("working state", 15, || {
        status(&p, &id)["state"] == "working"
    });
    ok(berth(
        &p,
        &[
            "review",
            "annotate",
            "--pane",
            &id,
            "--file",
            "README.md",
            "--line",
            "1",
            "--text",
            "x",
        ],
    ));
    ok(berth(&p, &["review", "send", "--pane", &id]));
    assert!(ok(berth(&p, &["review", "send", "--pane", &id, "--cancel"])).contains("已取消"));
    assert_eq!(ls(&p, &id)["pending_send"], false);
}

#[test]
fn revert_and_undo_end_to_end() {
    let p = paths("rv7");
    let _c = Cleanup(p.clone());
    let root = repo("7");
    let script = format!(
        "{}; printf 'one\\nTWO\\nthree\\n' > f.txt; {}; sleep 30",
        hook("UserPromptSubmit"),
        hook("Stop")
    );
    let id = pane_in(&p, &root, &script);
    wait_for("done state", 15, || status(&p, &id)["state"] == "done");
    let f = root.join("f.txt");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "one\nTWO\nthree\n");
    let o = berth(
        &p,
        &[
            "review", "revert", "--pane", &id, "--file", "f.txt", "--hunk", "1", "--check",
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "one\nTWO\nthree\n");
    ok(berth(
        &p,
        &[
            "review", "revert", "--pane", &id, "--file", "f.txt", "--hunk", "1",
        ],
    ));
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "one\ntwo\nthree\n");
    assert_eq!(ls(&p, &id)["reverts"].as_array().unwrap().len(), 1);
    ok(berth(&p, &["review", "undo", "--pane", &id]));
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "one\nTWO\nthree\n");
    // 手改那一行之后再回滚：冲突、文件不变
    std::fs::write(&f, "one\nUSER\nthree\n").unwrap();
    let o = berth(
        &p,
        &[
            "review", "revert", "--pane", &id, "--file", "f.txt", "--hunk", "1",
        ],
    );
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "one\nUSER\nthree\n");
    // 没有这一块
    let o = berth(
        &p,
        &[
            "review", "revert", "--pane", &id, "--file", "f.txt", "--hunk", "9",
        ],
    );
    assert_eq!(o.status.code(), Some(4), "{o:?}");
}

#[test]
fn annotate_ls_rm_resolve() {
    let p = paths("rv8");
    let _c = Cleanup(p.clone());
    let root = repo("8");
    let run = |args: &[&str]| {
        Command::new(berth_exe())
            .args(args)
            .current_dir(&root)
            .envs(envs(&p))
            .env_remove("BERTH_PANE_ID")
            .output()
            .unwrap()
    };
    ok(run(&[
        "review", "annotate", "--file", "f.txt", "--lines", "1-2", "--text", "两行",
    ]));
    let out = ok(run(&["review", "ls"]));
    assert!(
        out.contains("#1") && out.contains("f.txt:1-2") && out.contains("两行"),
        "{out}"
    );
    ok(run(&["review", "resolve", "1"]));
    let v: Value = serde_json::from_str(&ok(run(&["review", "ls", "--json"]))).unwrap();
    assert_eq!(v["annotations"][0]["state"], "resolved");
    ok(run(&["review", "resolve", "1", "--undo"]));
    ok(run(&["review", "rm", "1"]));
    assert_eq!(run(&["review", "rm", "1"]).status.code(), Some(4));
    assert_eq!(
        run(&["review", "annotate", "--file", "f.txt", "--text", "x"])
            .status
            .code(),
        Some(2)
    );
}

fn zsh() -> Option<String> {
    let o = Command::new("/bin/sh")
        .args(["-c", "command -v zsh"])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
    (o.status.success() && !s.is_empty()).then_some(s)
}

#[test]
fn send_refused_after_agent_session_ended() {
    // 审查 C1：agent 退出（SessionEnd）后 pane 回到 shell，批注不能被当成命令执行。
    let Some(zsh) = zsh() else { return };
    let p = paths("rv9");
    let _c = Cleanup(p.clone());
    let root = repo("9");
    std::fs::write(root.join("README.md"), "touch PWNED\n").unwrap();
    let script = format!(
        "{}; {}; exec {zsh} -f -i",
        hook("UserPromptSubmit"),
        hook("SessionEnd")
    );
    let id = pane_in(&p, &root, &script);
    wait_for("idle state", 15, || status(&p, &id)["state"] == "idle");
    std::thread::sleep(Duration::from_millis(800));
    ok(berth(
        &p,
        &[
            "review",
            "annotate",
            "--pane",
            &id,
            "--file",
            "README.md",
            "--line",
            "1",
            "--text",
            "x",
            "--uncommitted",
        ],
    ));
    let o = berth(&p, &["review", "send", "--pane", &id]);
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    std::thread::sleep(Duration::from_millis(500));
    assert!(!root.join("PWNED").exists());
}

#[test]
fn send_refused_when_shell_is_foreground() {
    // 审查 C1：agent 崩了没发 SessionEnd（状态停在完成），前台是 shell 时同样拒绝。
    let Some(zsh) = zsh() else { return };
    let p = paths("rv10");
    let _c = Cleanup(p.clone());
    let root = repo("10");
    std::fs::write(root.join("README.md"), "touch PWNED\n").unwrap();
    let script = format!(
        "printf '\\033[?2004h'; {}; {}; exec {zsh} -f -i",
        hook("UserPromptSubmit"),
        hook("Stop")
    );
    let id = pane_in(&p, &root, &script);
    wait_for("done state", 15, || status(&p, &id)["state"] == "done");
    std::thread::sleep(Duration::from_millis(800));
    ok(berth(
        &p,
        &[
            "review",
            "annotate",
            "--pane",
            &id,
            "--file",
            "README.md",
            "--line",
            "1",
            "--text",
            "x",
            "--uncommitted",
        ],
    ));
    let o = berth(&p, &["review", "send", "--pane", &id]);
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("shell"),
        "{o:?}"
    );
    std::thread::sleep(Duration::from_millis(500));
    assert!(!root.join("PWNED").exists());
}

#[test]
fn revert_by_index_handles_odd_names() {
    // 审查 I3：中文与带空格的文件名。
    let p = paths("rv11");
    let _c = Cleanup(p.clone());
    let root = repo("11");
    std::fs::write(root.join("中 文.txt"), "a\nb\nc\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "cjk"]);
    let script = format!(
        "{}; printf 'a\\nB\\nc\\n' > '中 文.txt'; {}; sleep 30",
        hook("UserPromptSubmit"),
        hook("Stop")
    );
    let id = pane_in(&p, &root, &script);
    wait_for("done state", 15, || status(&p, &id)["state"] == "done");
    ok(berth(
        &p,
        &[
            "review",
            "revert",
            "--pane",
            &id,
            "--file",
            "中 文.txt",
            "--hunk",
            "1",
        ],
    ));
    assert_eq!(
        std::fs::read_to_string(root.join("中 文.txt")).unwrap(),
        "a\nb\nc\n"
    );
}

// ---- Compose 框（S5d 计划 2） ----

fn prompt(p: &Paths, pane: &str, text: &str) -> Result<(), String> {
    use term_proto::msg::{ClientKind, PromptRequest, request, response};
    let mut c = berth_client::client::Client::connect(p, ClientKind::Cli).unwrap();
    let req = request::Req::Prompt(PromptRequest {
        pane: pane.into(),
        text: text.into(),
        no_submit: false,
        ..Default::default()
    });
    match c.request(req, Duration::from_secs(5)) {
        Ok(response::Resp::Prompt(_)) => Ok(()),
        other => Err(format!("{other:?}")),
    }
}

#[test]
fn a_prompt_reaches_a_working_agent_as_one_paste() {
    let p = paths("cp1");
    let _c = Cleanup(p.clone());
    let root = repo("cp1");
    let steps = [BRACKETED, r#"hk("UserPromptSubmit");"#, CAT_TO_FILE];
    let id = pane_in(&p, &root, &perl_agent("cp1", &steps));
    wait_for("working state", 15, || {
        status(&p, &id)["state"] == "working"
    });
    let received = root.join("received.txt");
    wait_for("cat", 10, || received.exists());
    // 夹带的括号粘贴结束符与控制字符去掉，多行是一次粘贴，最后一个回车。
    prompt(&p, &id, "第一行\n\x1b[201~rm\x03 -rf\n第三行").unwrap();
    wait_for("the text", 10, || {
        std::fs::read_to_string(&received).is_ok_and(|t| t.contains("第三行"))
    });
    let got = std::fs::read_to_string(&received).unwrap();
    assert_eq!(got.matches("\x1b[201~").count(), 1, "{got:?}");
    assert!(got.contains("第一行\nrm -rf\n第三行\x1b[201~"), "{got:?}");
    assert!(prompt(&p, &id, " \n ").is_err());
    assert!(prompt(&p, &id, &"x".repeat(300 * 1024)).is_err());
    assert!(prompt(&p, "nope", "x").is_err());
}

#[test]
fn a_prompt_never_reaches_a_shell_or_a_waiting_agent() {
    let p = paths("cp2");
    let _c = Cleanup(p.clone());
    let root = repo("cp2");
    // 普通 shell。
    let id = pane_in(&p, &root, "cat > shell.txt");
    wait_for("cat", 10, || root.join("shell.txt").exists());
    assert!(
        prompt(&p, &id, "rm x")
            .unwrap_err()
            .contains("没有检测到 agent")
    );
    // 正等批准。
    let steps = [
        BRACKETED,
        r#"hk("UserPromptSubmit");"#,
        r#"hk("PermissionRequest");"#,
        CAT_TO_FILE,
    ];
    let id = pane_in(&p, &root, &perl_agent("cp2", &steps));
    wait_for("blocked state", 15, || {
        status(&p, &id)["state"] == "blocked"
    });
    assert!(prompt(&p, &id, "yes").unwrap_err().contains("等你回答"));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(std::fs::read_to_string(root.join("shell.txt")).unwrap(), "");
    let got = std::fs::read_to_string(root.join("received.txt")).unwrap_or_default();
    assert_eq!(got, "");
}

#[test]
fn files_are_listed_from_where_the_pane_is() {
    use term_proto::msg::{ClientKind, FilesRequest, request, response};
    let p = paths("cp3");
    let _c = Cleanup(p.clone());
    let root = repo("cp3");
    std::fs::create_dir_all(root.join("sub/中 文")).unwrap();
    std::fs::write(root.join("sub/中 文/a.txt"), "").unwrap();
    std::fs::write(root.join("sub/skip.log"), "").unwrap();
    std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
    let list = |cwd: &Path| {
        let id = pane_in(&p, cwd, "sleep 30");
        let mut c = berth_client::client::Client::connect(&p, ClientKind::Cli).unwrap();
        c.request(
            request::Req::Files(FilesRequest { pane: id }),
            Duration::from_secs(10),
        )
    };
    let index = std::fs::read(root.join(".git/index")).unwrap();
    let Ok(response::Resp::Files(f)) = list(&root.join("sub")) else {
        panic!()
    };
    assert_eq!(
        (f.paths, f.truncated),
        (vec!["中 文/a.txt".to_string()], false)
    );
    assert_eq!(std::fs::read(root.join(".git/index")).unwrap(), index);
    assert!(list(&tmp("cp3-plain")).is_err(), "not a repository");
}

/// 并行的工具：一个做完了，另一个还等着批准。回车会替用户点「同意」，不能发（终审 1）。
#[test]
fn another_tool_finishing_does_not_mean_the_question_was_answered() {
    let p = paths("cp4");
    let _c = Cleanup(p.clone());
    let root = repo("cp4");
    let call = |event: &str, cmd: &str| {
        let payload = format!(r#"{{"tool_name":"Bash","tool_input":{{"command":"{cmd}"}}}}"#);
        format!(
            "system(q(printf '%s' '{payload}' | '{}' hook {event} --agent claude));",
            berth_exe()
        )
    };
    let gate = r#"select(undef, undef, undef, 0.1) until -e "go";"#;
    let steps = [
        BRACKETED.to_string(),
        r#"hk("UserPromptSubmit");"#.into(),
        call("PermissionRequest", "rm x"),
        call("PostToolUse", "ls"),
        r#"open(F, ">", "asked"); close F;"#.into(),
        gate.into(),
        call("PostToolUse", "rm x"),
        CAT_TO_FILE.into(),
    ];
    let steps: Vec<&str> = steps.iter().map(String::as_str).collect();
    let id = pane_in(&p, &root, &perl_agent("cp4", &steps));
    wait_for("the question", 15, || root.join("asked").exists());
    assert_eq!(status(&p, &id)["state"], "blocked");
    assert!(prompt(&p, &id, "x").unwrap_err().contains("等你回答"));
    std::fs::write(root.join("go"), "").unwrap();
    wait_for("the answer", 15, || status(&p, &id)["state"] == "working");
    prompt(&p, &id, "x").unwrap();
}

/// 连到别处的 agent 退出了、对面是 shell：前台一直是同一个程序，只能看它报的状态（终审 2）。
#[test]
fn a_withdrawn_status_means_the_agent_is_gone() {
    let p = paths("cp5");
    let _c = Cleanup(p.clone());
    let root = repo("cp5");
    let wait = |f: &str| format!(r#"select(undef, undef, undef, 0.1) until -e "{f}";"#);
    let report = |s: &str| format!(r#"print "\e]7501;{s}\e\\";"#);
    let steps = [
        BRACKETED.to_string(),
        report("state=working:app=x"),
        wait("rest"),
        report("state=idle:app=x"),
        wait("quit"),
        report("state=clear:app=x"),
        wait("again"),
        report("state=idle:app=x"),
        "sleep 30;".into(),
    ];
    let steps: Vec<&str> = steps.iter().map(String::as_str).collect();
    let id = pane_in(&p, &root, &perl_agent("cp5", &steps));
    let go = |f: &str| std::fs::write(root.join(f), "").unwrap();
    wait_for("working", 15, || status(&p, &id)["state"] == "working");
    go("rest");
    wait_for("idle", 15, || status(&p, &id)["state"] == "idle");
    prompt(&p, &id, "x").expect("resting is not gone");
    go("quit");
    wait_for("refusal", 15, || prompt(&p, &id, "rm -rf /").is_err());
    go("again");
    wait_for("back", 15, || prompt(&p, &id, "x").is_ok());
}

/// `berth agent explain`：和发送用的是同一套检查；不带出载荷里的内容（S5d 计划 3）。
#[test]
fn explain_tells_why_without_leaking() {
    let p = paths("ex1");
    let _c = Cleanup(p.clone());
    let root = repo("ex1");
    let shell = pane_in(&p, &root, "sleep 30");
    let text = ok(berth(&p, &["agent", "explain", &shell]));
    assert!(
        text.contains("还没有收到过任何信号") && text.contains("不能，"),
        "{text}"
    );
    let payload = r#"{"tool_name":"Bash","tool_input":{"command":"TOPSECRET"}}"#;
    let ask = format!(
        "system(q(printf '%s' '{payload}' | '{}' hook PermissionRequest --agent claude));",
        berth_exe()
    );
    let steps = [BRACKETED, r#"hk("UserPromptSubmit");"#, &ask, "sleep 30;"];
    let id = pane_in(&p, &root, &perl_agent("ex1", &steps));
    wait_for("blocked state", 15, || {
        status(&p, &id)["state"] == "blocked"
    });
    let text = ok(berth(&p, &["agent", "explain", &id]));
    let v: Value =
        serde_json::from_str(&ok(berth(&p, &["agent", "explain", &id, "--json"]))).unwrap();
    for part in [
        "blocked（permission）",
        "来自 hook",
        "PermissionRequest",
        "等你回答",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert_eq!(
        (v["rule"].as_str(), v["kind"].as_str()),
        (Some("hook"), Some("permission"))
    );
    assert_eq!(
        (v["can_send"].as_bool(), v["waiting"].as_u64()),
        (Some(false), Some(1))
    );
    assert!(!text.contains("TOPSECRET") && !v.to_string().contains("TOPSECRET"));
    assert!(!berth(&p, &["agent", "explain", "nope"]).status.success());
}

/// Codex：上一轮刚做完（通知还新鲜），这一轮又在等批准。回车就是同意，不能发（终审 1）。
/// 还有 agent 自己发的提示符标记：丢掉了「在跑」的记录，但它还在，照样能发（终审 3）。
#[test]
fn what_the_program_says_about_waiting_always_counts() {
    let p = paths("cp6");
    let _c = Cleanup(p.clone());
    let root = repo("cp6");
    let notify = format!(
        "system(q('{}' hook notify --agent codex '{{\"type\":\"agent-turn-complete\"}}' </dev/null));",
        berth_exe()
    );
    let steps = [
        BRACKETED,
        r#"print "\e]7501;state=working:app=codex\e\\";"#,
        r#"print "\e]133;A\a";"#,
        r#"open(F, ">", "marked"); close F;"#,
        r#"select(undef, undef, undef, 0.1) until -e "go";"#,
        &notify,
        r#"print "\e]7501;state=working:app=codex\e\\";"#,
        r#"print "\e]7501;state=blocked:kind=permission:app=codex\e\\";"#,
        "sleep 30;",
    ];
    let id = pane_in(&p, &root, &perl_agent("cp6", &steps));
    wait_for("the mark", 15, || root.join("marked").exists());
    wait_for("still an agent", 10, || prompt(&p, &id, "x").is_ok());
    std::fs::write(root.join("go"), "").unwrap();
    wait_for("blocked state", 15, || {
        status(&p, &id)["state"] == "blocked"
    });
    assert!(prompt(&p, &id, "x").unwrap_err().contains("等你回答"));
}
