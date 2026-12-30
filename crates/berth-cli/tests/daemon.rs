mod common;

use common::*;

fn json(s: &str) -> serde_json::Value {
    serde_json::from_str(s).unwrap_or_else(|e| panic!("bad json {s:?}: {e}"))
}

/// 测试结束时停掉自动拉起的 daemon。
struct Cleanup(berthd::paths::Paths);

impl Drop for Cleanup {
    fn drop(&mut self) {
        shutdown(&self.0);
    }
}

#[test]
fn autostarted_daemon_outlives_the_cli() {
    let p = paths("auto");
    let _c = Cleanup(p.clone());
    let mut args = vec!["pane", "new", "--"];
    let argv = sh(&sleep_cmd(30));
    args.extend(argv.iter().map(String::as_str));
    ok(berth(&p, &args));
    // 拉起它的 CLI 进程已经结束，daemon 仍在。
    let v = json(&ok(berth(&p, &["daemon", "status", "--json"])));
    assert_eq!(v["running"], true);
    let launch = v["launch"].as_str().unwrap().to_string();
    if cfg!(target_os = "macos") {
        assert_eq!(launch, "setsid");
    }
    #[cfg(unix)]
    {
        let pid = v["pid"].as_i64().expect("pid") as libc::pid_t;
        // SAFETY: getsid 只读进程信息。
        let (theirs, ours) = unsafe { (libc::getsid(pid), libc::getsid(0)) };
        assert!(
            theirs > 0 && theirs != ours,
            "daemon must not share our session ({theirs} vs {ours})"
        );
    }
    #[cfg(windows)]
    assert!(launch == "windows" || launch == "windows-job", "{launch}");
}

#[test]
fn stop_then_status_reports_not_running() {
    let p = paths("stop");
    let _c = Cleanup(p.clone());
    ok(berth(&p, &["daemon", "start"]));
    ok(berth(&p, &["daemon", "stop"]));
    let o = berth(&p, &["daemon", "status", "--json"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(json(&stdout(&o))["running"], false);
}

#[test]
fn start_twice_is_fine() {
    let p = paths("twice");
    let _c = Cleanup(p.clone());
    ok(berth(&p, &["daemon", "start"]));
    let second = ok(berth(&p, &["daemon", "start"]));
    assert!(second.contains("已在运行"), "{second}");
}

#[test]
fn log_is_rotated_when_large() {
    let p = paths("rotate");
    let _c = Cleanup(p.clone());
    let logs = p.data_dir.join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("berthd.log"), vec![b'x'; 11 * 1024 * 1024]).unwrap();
    ok(berth(&p, &["daemon", "start"]));
    assert!(logs.join("berthd.log.1").exists());
    let len = std::fs::metadata(logs.join("berthd.log"))
        .map(|m| m.len())
        .unwrap_or(0);
    assert!(len < 1024 * 1024, "new log is {len} bytes");
}

#[test]
fn stop_keeps_pane_processes_running() {
    // daemon 退出不结束持有进程（ADR-0009）；Linux 上用 systemd 拉起时也必须成立。
    let p = paths("keep");
    let _c = Cleanup(p.clone());
    let argv = sh(&sleep_cmd(60));
    let mut args = vec!["pane", "new", "--"];
    args.extend(argv.iter().map(String::as_str));
    let id = ok(berth(&p, &args)).trim().to_string();
    ok(berth(&p, &["daemon", "stop"]));
    let v = json(&ok(berth(&p, &["ls", "--json"])));
    let pane = v["panes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == id.as_str())
        .cloned();
    assert_eq!(
        pane.map(|x| x["alive"].clone()),
        Some(serde_json::Value::Bool(true))
    );
}

#[test]
fn stop_then_start_right_away() {
    // 升级脚本常见的 `berth daemon stop && berth daemon start`：新 daemon 不能撞上还没释放的锁。
    let p = paths("restart");
    let _c = Cleanup(p.clone());
    ok(berth(&p, &["daemon", "start"]));
    ok(berth(&p, &["daemon", "stop"]));
    ok(berth(&p, &["daemon", "start"]));
}

#[cfg(windows)]
#[test]
fn breakaway_refusal_is_reported() {
    // 不允许降级时：作业对象拒绝脱离就以退出码 5 失败，status 说明原因；
    // 没有作业限制的机器上则正常启动。
    let p = paths("refuse");
    let _c = Cleanup(p.clone());
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(["daemon", "start"])
        .env("BERTH_RUN_DIR", &p.run_dir)
        .env("BERTH_DATA_DIR", &p.data_dir)
        .env("BERTH_CONFIG", p.data_dir.join("config.toml"))
        .env("BERTH_PTY_EXE", holder_exe())
        .env("BERTHD_EXE", berthd_exe())
        .env_remove("BERTH_ALLOW_NO_BREAKAWAY")
        .output()
        .unwrap();
    if o.status.success() {
        return;
    }
    assert_eq!(o.status.code(), Some(5));
    let status = berth(&p, &["daemon", "status"]);
    assert!(
        stdout(&status).contains("上次启动失败"),
        "{}",
        stdout(&status)
    );
}

#[cfg(unix)]
#[test]
fn daemon_started_inside_a_pane_does_not_carry_its_tag() {
    // 在某个 pane 里运行 `berth` 拉起 daemon：daemon 不能带着那个 pane 的标签，
    // 否则关闭那个 pane 时 kill_tree 会把 daemon（以及所有 pane）一起结束。
    let p = paths("tag");
    let _c = Cleanup(p.clone());
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(["daemon", "start"])
        .envs(envs(&p))
        .env("BERTH_HOLDER", "outer-pane-tag")
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
    let v = json(&ok(berth(&p, &["daemon", "status", "--json"])));
    let pid = v["pid"].as_i64().expect("pid") as u32;
    assert!(!berth_pty::pty::process_has_tag(pid, "outer-pane-tag"));
}

/// `berth daemon stats --json`：pane 数、处理过的消息数、各 pane 的历史。
#[test]
fn daemon_stats_json() {
    let p = paths("stats");
    let _c = Cleanup(p.clone());
    let mut args = vec!["pane", "new", "--"];
    let argv = sh(&sleep_cmd(30));
    args.extend(argv.iter().map(String::as_str));
    ok(berth(&p, &args));
    let v = json(&ok(berth(&p, &["daemon", "stats", "--json"])));
    assert_eq!(v["panes"], 1);
    assert!(v["handled"].as_u64().unwrap() > 0);
    assert_eq!(v["pane_stats"].as_array().unwrap().len(), 1);
    let text = ok(berth(&p, &["daemon", "stats"]));
    assert!(text.starts_with("berthd "), "{text}");
}
