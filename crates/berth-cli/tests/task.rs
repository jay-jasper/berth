//! 编排协议 `berth task`（P4 K）：协调者派活、worker 交回执、没交回执的这一轮结束了、冒充的回执被拒、daemon 重启后记录还在。
//! 假 agent 是 perl 程序（占着前台、开括号粘贴、用 hook 报状态），只在 Unix 上测。
#![cfg(unix)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use common::*;
use serde_json::Value;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("btask{}{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// 一个 perl 假 agent：开括号粘贴，先执行 `start`，报一轮结束；之后每收到一次粘贴执行 `on_paste`（`$in` 是收到的文字）。
fn agent(dir: &Path, name: &str, start: &str, on_paste: &str) -> String {
    let berth = env!("CARGO_BIN_EXE_berth");
    let file = dir.join(format!("{name}.pl"));
    let src = format!(
        r#"$| = 1;
sub hk {{ system("'{berth}' hook $_[0] --agent claude </dev/null"); }}
sub berth {{ my $c = shift; return `'{berth}' $c`; }}
print "\e[?2004h";
{start}
hk("UserPromptSubmit"); hk("Stop");
$/ = "\e[201~";
while (my $in = <STDIN>) {{
    open(my $log, '>>', '{name}.log'); print $log $in; close($log);
    {on_paste}
}}
"#
    );
    std::fs::write(&file, src).unwrap();
    format!("exec perl '{}'", file.display())
}

fn pane(p: &berth_client::paths::Paths, cwd: &Path, script: &str) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(["pane", "new", "--cwd"])
        .arg(cwd)
        .args(["--", "/bin/sh", "-c", script])
        .envs(envs(p))
        .output()
        .unwrap();
    ok(o).trim().to_string()
}

fn state(p: &berth_client::paths::Paths, id: &str) -> Value {
    let v: Value = serde_json::from_str(&ok(berth(p, &["ls", "--json"]))).unwrap();
    v["panes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == id)
        .map(|x| x["status"]["state"].clone())
        .unwrap_or(Value::Null)
}

fn tasks(p: &berth_client::paths::Paths) -> Vec<Value> {
    let v: Value = serde_json::from_str(&ok(berth(p, &["task", "ls", "--json"]))).unwrap();
    v.as_array().unwrap().clone()
}

#[test]
fn a_coordinator_hands_out_work_and_hears_back() {
    let d = start_daemon("task1");
    let p = d.paths.clone();
    let dir = tmp("1");
    // 协调者：开两件活（在 pane 里开，它就是协调者），然后闲着，收到的话记进 coord.log。
    let coord = pane(
        &p,
        &dir,
        &agent(
            &dir,
            "coord",
            r#"sleep 1;
open(my $f, '>', 'ids'); print $f berth("task new --text 'build the parser'"); print $f berth("task new --text 'write the docs'"); close($f);"#,
            "",
        ),
    );
    // worker 1 做完交回执；worker 2 这一轮结束了不交。
    let w1 = pane(
        &p,
        &dir,
        &agent(
            &dir,
            "w1",
            "",
            r#"if ($in =~ /dispatch (\d+)/) { my $d = $1; hk("UserPromptSubmit"); berth("task done $d --result 'parser ok'"); hk("Stop"); }"#,
        ),
    );
    let w2 = pane(
        &p,
        &dir,
        &agent(
            &dir,
            "w2",
            "",
            r#"if ($in =~ /dispatch (\d+)/) { hk("UserPromptSubmit"); hk("Stop"); }"#,
        ),
    );
    for id in [&coord, &w1, &w2] {
        wait_for("agents done", 20, || state(&p, id) == "done");
    }
    let ids = std::fs::read_to_string(dir.join("ids")).unwrap();
    let ids: Vec<&str> = ids.split_whitespace().collect();
    let (a, b) = (ids[0], ids[1]);
    let all = tasks(&p);
    assert_eq!(all[0]["coordinator"], coord.as_str(), "{all:?}");
    assert_eq!(all[0]["run"], coord.as_str());

    let da = ok(berth(&p, &["task", "send", a, "--to", &w1]));
    ok(berth(&p, &["task", "send", b, "--to", &w2]));
    let waited = ok(berth(
        &p,
        &["task", "wait", a, b, "--timeout", "30", "--json"],
    ));
    let lines: Vec<Value> = serde_json::from_str::<Value>(&waited)
        .unwrap()
        .as_array()
        .unwrap()
        .clone();
    let d_of = |t: &Value| t["dispatches"][0].clone();
    assert_eq!(d_of(&lines[0])["state"], "done", "{waited}");
    assert_eq!(d_of(&lines[0])["result"], "parser ok");
    assert_eq!(d_of(&lines[1])["state"], "ended", "{waited}");
    // worker 收到的是活本身加上编号。
    let got = std::fs::read_to_string(dir.join("w1.log")).unwrap();
    assert!(got.contains("build the parser") && got.contains(&format!("dispatch {}", da.trim())));
    // 协调者被叫醒了：两句话都送到了。
    wait_for("notes", 30, || {
        std::fs::read_to_string(dir.join("coord.log"))
            .is_ok_and(|t| t.contains("做完了") && t.contains("没有交回执"))
    });
    let notes = std::fs::read_to_string(dir.join("coord.log")).unwrap();
    assert!(
        notes.contains("parser ok") && notes.contains(&w2),
        "{notes}"
    );

    // 连着给同一个 worker 派两件：第二件等它接手第一件之后再送，两件都交了回执（审查 C1）。
    let c = ok(berth(&p, &["task", "new", "--text", "one"]));
    let e = ok(berth(&p, &["task", "new", "--text", "two"]));
    ok(berth(&p, &["task", "send", c.trim(), "--to", &w1]));
    ok(berth(&p, &["task", "send", e.trim(), "--to", &w1]));
    let both = ok(berth(
        &p,
        &[
            "task",
            "wait",
            c.trim(),
            e.trim(),
            "--timeout",
            "30",
            "--json",
        ],
    ));
    let both: Value = serde_json::from_str(&both).unwrap();
    for t in both.as_array().unwrap() {
        assert_eq!(t["dispatches"][0]["state"], "done", "{both}");
    }
    // 一直在做的 worker：侧栏里写着它手上的活；做完的 worker 那一句清掉了。
    let w3 = pane(
        &p,
        &dir,
        &agent(
            &dir,
            "w3",
            "",
            r#"if ($in =~ /dispatch (\d+)/) { hk("UserPromptSubmit"); }"#,
        ),
    );
    wait_for("w3 done", 20, || state(&p, &w3) == "done");
    ok(berth(&p, &["task", "send", a, "--to", &w3]));
    let line = |id: &str| -> String {
        let c =
            berth_client::client::Client::connect(&p, term_proto::msg::ClientKind::Cli).unwrap();
        c.snapshot()
            .panes
            .iter()
            .find(|x| x.id == id)
            .map(|x| x.tasks.clone())
            .unwrap_or_default()
    };
    let want = format!("1 件活 · 在做 task {a}");
    let deadline = Instant::now() + Duration::from_secs(10);
    while line(&w3) != want {
        assert!(
            Instant::now() < deadline,
            "sidebar line {:?}; tasks {}",
            line(&w3),
            ok(berth(&p, &["task", "ls"]))
        );
        std::thread::sleep(Duration::from_millis(150));
    }
    assert_eq!(line(&w1), "");
    // 不在 worker 的 pane 里交的回执：拒绝。
    let o = berth(&p, &["task", "done", da.trim(), "--result", "fake"]);
    assert!(!o.status.success(), "{o:?}");
    assert!(String::from_utf8_lossy(&o.stderr).contains("只能在那个 pane 里"));
    // 送不进去的 pane（里面是 shell）：直接拒绝，不排队。
    let sh = pane(&p, &dir, "cat > shell.txt");
    wait_for("shell", 10, || dir.join("shell.txt").exists());
    let o = berth(&p, &["task", "send", a, "--to", &sh]);
    assert!(!o.status.success(), "{o:?}");
    let o = berth(&p, &["task", "send", "999", "--to", &w1]);
    assert!(!o.status.success(), "{o:?}");
    // 没派出去的活不能等；等到时限是退出码 6。
    let fresh = ok(berth(&p, &["task", "new", "--text", "later"]));
    let o = berth(&p, &["task", "wait", fresh.trim()]);
    assert_eq!(o.status.code(), Some(2), "{o:?}");
    let o = berth(&p, &["task", "wait", a, "--timeout", "1"]);
    assert_eq!(o.status.code(), Some(6), "{o:?}");
    drop(d);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tasks_survive_a_daemon_restart() {
    let mut d = start_daemon("task2");
    let p = d.paths.clone();
    let id = ok(berth(
        &p,
        &["task", "new", "--text", "keep me", "--run", "r1"],
    ));
    d.kill();
    let mut child = Command::new(berthd_exe())
        .arg("--foreground")
        .envs(envs(&p))
        .spawn()
        .unwrap();
    wait_for("restart", 10, || {
        berth_client::client::Client::connect(&p, term_proto::msg::ClientKind::Cli).is_ok()
    });
    let all = tasks(&p);
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0]["id"].to_string(), id.trim());
    assert_eq!(all[0]["run"], "r1");
    assert_eq!(all[0]["coordinator"], "", "not opened in a pane");
    // 新开的编号接着往后。
    let next = ok(berth(&p, &["task", "new", "--text", "x"]));
    assert!(next.trim().parse::<u64>().unwrap() > id.trim().parse::<u64>().unwrap());
    shutdown(&p);
    let _ = child.wait();
}
