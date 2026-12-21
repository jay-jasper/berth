//! daemon 的通知规则：经 `StateOp::Notify` 告诉窗口（S2b 计划 3 Task 1）。
#![cfg(unix)]

mod common;

use std::time::{Duration, Instant};

use berth_client::client::Client;
use common::*;
use term_proto::frame_msg::Frame;
use term_proto::msg::{ClientKind, NotifyEvent, state_op};

struct Cleanup(berth_client::paths::Paths);

impl Drop for Cleanup {
    fn drop(&mut self) {
        shutdown(&self.0);
    }
}

fn pane(p: &berth_client::paths::Paths, script: &str) -> String {
    let mut args = vec!["pane", "new", "--"];
    let argv = sh(script);
    args.extend(argv.iter().map(String::as_str));
    ok(berth(p, &args)).trim().to_string()
}

/// 在 `secs` 秒内收到的 Notify 与 UpsertAttention 个数。
fn collect(
    rx: &std::sync::mpsc::Receiver<Result<Frame, berth_client::client::ClientError>>,
    secs: u64,
    stop_on_notify: bool,
) -> (Vec<NotifyEvent>, usize) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    let (mut notes, mut items) = (Vec::new(), 0);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let Ok(Ok(Frame::StatePatch(p))) = rx.recv_timeout(left) else {
            continue;
        };
        for op in p.ops {
            match op.op {
                Some(state_op::Op::Notify(n)) => notes.push(n),
                Some(state_op::Op::UpsertAttention(_)) => items += 1,
                _ => {}
            }
        }
        if stop_on_notify && !notes.is_empty() {
            break;
        }
    }
    (notes, items)
}

#[test]
fn turn_done_sends_background_notice() {
    let p = paths("nt1");
    let _c = Cleanup(p.clone());
    ok(berth(&p, &["ls"]));
    let (_snap, _w, rx) = Client::connect(&p, ClientKind::App).unwrap().split();
    let b = env!("CARGO_BIN_EXE_berth");
    let id = pane(
        &p,
        &format!(
            "sleep 1; '{b}' hook UserPromptSubmit --agent claude < /dev/null; '{b}' hook Stop --agent claude < /dev/null; sleep 30"
        ),
    );
    let (notes, _) = collect(&rx, 10, true);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].pane, id);
    assert!(notes[0].background_only);
}

#[test]
fn plain_notification_sends_no_notice() {
    let p = paths("nt2");
    let _c = Cleanup(p.clone());
    let id = pane(&p, "sleep 30");
    let (_snap, _w, rx) = Client::connect(&p, ClientKind::App).unwrap().split();
    ok(berth(&p, &["notify", "--pane", &id, "x"]));
    let (notes, items) = collect(&rx, 2, false);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(items, 1);
}

// ---- [notify] command（通知接外部命令规格）

/// 配好 `[notify]`：命令把收到的每一行接到返回的文件后面。`berth pane …` 起的 daemon 会读它。
fn with_command(p: &berth_client::paths::Paths, rest: &str) -> std::path::PathBuf {
    std::fs::create_dir_all(&p.data_dir).unwrap();
    let got = p.data_dir.join("got");
    let config = format!(
        "[notify]\ncommand = [\"/bin/sh\", \"-c\", \"cat >> '{}'\"]\n{rest}\n",
        got.display()
    );
    std::fs::write(p.data_dir.join("config.toml"), config).unwrap();
    got
}

fn lines(got: &std::path::Path) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(got).unwrap_or_default();
    let parse = |l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{l:?}: {e}"));
    text.lines().map(parse).collect()
}

fn wait_lines(got: &std::path::Path, n: usize) -> Vec<serde_json::Value> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let l = lines(got);
        if l.len() >= n {
            return l;
        }
        assert!(Instant::now() < deadline, "only {l:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn the_command_gets_the_notice_as_data() {
    let p = paths("nc1");
    let _c = Cleanup(p.clone());
    let got = with_command(&p, "events = [\"done\", \"message\"]\ndelay_secs = 0");
    let b = env!("CARGO_BIN_EXE_berth");
    let id = pane(
        &p,
        &format!(
            "'{b}' hook UserPromptSubmit --agent claude < /dev/null; '{b}' hook Stop --agent claude < /dev/null; sleep 30"
        ),
    );
    let l = wait_lines(&got, 1);
    assert_eq!(l[0]["event"], "done");
    assert_eq!(l[0]["pane"], id.as_str());
    assert_eq!(
        (&l[0]["source"], &l[0]["agent"]),
        (&"hook".into(), &"claude".into())
    );
    assert!(!l[0]["cwd"].as_str().unwrap().is_empty());
    // 文字原样到达，不会被谁解释；不带 pane 的也送。
    let nasty = "$(touch /tmp/nope) `id` \"quoted\" 'single' ; rm";
    ok(std::process::Command::new(b)
        .args(["notify", nasty, "正文"])
        .envs(envs(&p))
        .env_remove("BERTH_PANE_ID")
        .output()
        .unwrap());
    let l = wait_lines(&got, 2);
    assert_eq!(l[1]["event"], "message");
    assert_eq!(
        (&l[1]["title"], &l[1]["body"]),
        (&nasty.into(), &"正文".into())
    );
    assert_eq!(l[1]["pane"], "");
}

#[test]
fn seen_unwanted_and_forged_notices_do_not_run_it() {
    let p = paths("nc2");
    let _c = Cleanup(p.clone());
    let got = with_command(&p, "events = [\"message\"]\ndelay_secs = 2");
    let b = env!("CARGO_BIN_EXE_berth");
    // done 没有选；终端输出里的通知谁都能写。
    let forged = pane(
        &p,
        &format!(
            "printf '\\033]9;forged\\007'; '{b}' hook UserPromptSubmit --agent claude < /dev/null; '{b}' hook Stop --agent claude < /dev/null; sleep 30"
        ),
    );
    let seen = pane(&p, "sleep 30");
    let busy = pane(&p, "sleep 30");
    ok(berth(&p, &["notify", "--pane", &seen, "看过的"]));
    ok(berth(&p, &["inbox", "read", &seen]));
    // 等的时候又来一条：只送最新的。
    ok(berth(&p, &["notify", "--pane", &busy, "旧的"]));
    ok(berth(&p, &["notify", "--pane", &busy, "新的"]));
    let l = wait_lines(&got, 1);
    std::thread::sleep(Duration::from_millis(1500));
    let l2 = lines(&got);
    assert_eq!(l.len(), l2.len(), "{l2:?}");
    assert_eq!(
        (&l2[0]["title"], &l2[0]["pane"]),
        (&"新的".into(), &busy.into())
    );
    assert!(ok(berth(&p, &["inbox", "--json"])).contains(&forged));

    // 用户正看着那个 pane（窗口报告的焦点）：不送。
    let mut app = Client::connect(&p, ClientKind::App).unwrap();
    let focus = term_proto::msg::SetFocus { pane: seen.clone() };
    app.command(term_proto::msg::command_envelope::Command::SetFocus(focus))
        .unwrap();
    ok(berth(&p, &["notify", "--pane", &seen, "正看着"]));
    std::thread::sleep(Duration::from_millis(3000));
    assert_eq!(lines(&got).len(), 1, "{:?}", lines(&got));
}

#[test]
fn testing_the_command_reports_how_it_went() {
    let p = paths("nc3");
    let _c = Cleanup(p.clone());
    // 没配：说明白。
    let o = berth(&p, &["notify", "--test"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("没有配置"));
    // events 与延迟都不管。改了配置不用重启。
    let got = with_command(&p, "events = []\ndelay_secs = 600");
    ok(berth(&p, &["notify", "--test"]));
    assert_eq!(lines(&got).len(), 1);
    assert!(!ok(berth(&p, &["inbox"])).contains("测试通知"));
    std::fs::write(
        p.data_dir.join("config.toml"),
        "[notify]\ncommand = [\"/bin/sh\", \"-c\", \"echo broken token >&2; exit 7\"]\n",
    )
    .unwrap();
    let o = berth(&p, &["notify", "--test"]);
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(
        !o.status.success() && err.contains('7') && err.contains("broken token"),
        "{err}"
    );
    // 要么给标题，要么 --test。
    assert!(!berth(&p, &["notify"]).status.success());
}

/// 终审 C1：等着的时候命令被清空，之后配回来还能用；I1：失败时日志里没有通知内容。
#[test]
fn emptying_the_command_midway_does_not_wedge_it() {
    let p = paths("nc4");
    let _c = Cleanup(p.clone());
    with_command(&p, "events = [\"message\"]\ndelay_secs = 1");
    let b = env!("CARGO_BIN_EXE_berth");
    let send = |title: &str| {
        ok(std::process::Command::new(b)
            .args(["notify", title])
            .envs(envs(&p))
            .env_remove("BERTH_PANE_ID")
            .output()
            .unwrap())
    };
    for i in 0..5 {
        send(&format!("早的 {i}"));
    }
    let config = p.data_dir.join("config.toml");
    std::fs::write(&config, "[notify]\ncommand = []\n").unwrap();
    send("让它重读配置");
    std::thread::sleep(Duration::from_millis(1800));
    std::fs::write(
        &config,
        "[notify]\ncommand = [\"/bin/sh\", \"-c\", \"cat >&2; exit 9\"]\nevents = [\"message\"]\ndelay_secs = 0\n",
    )
    .unwrap();
    send("SECRET-TEXT");
    // 等它真的跑完再换配置：机器忙时会晚。
    let log = || std::fs::read_to_string(p.data_dir.join("logs/berthd.log")).unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(20);
    while !log().contains("exit status: 9") && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    let got = with_command(&p, "events = [\"message\"]\ndelay_secs = 0");
    for i in 0..6 {
        send(&format!("晚的 {i}"));
    }
    // 机器忙时，「早的」可能在清空之前就到点送出了：只数晚的。
    let is_late = |l: &serde_json::Value| l["title"].as_str().unwrap().starts_with("晚的");
    let late = || lines(&got).iter().filter(|l| is_late(l)).count();
    let until = Instant::now() + Duration::from_secs(20);
    while late() < 6 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(late(), 6);
    let log = log();
    assert!(
        !log.contains("panicked") && !log.contains("SECRET-TEXT"),
        "{log}"
    );
    assert!(log.contains("exit status: 9"), "{log}");
}

/// 终审 I2：等的时候 agent 已经不在等人了（用户拒绝了、退出了）：不说「在等你」。
#[test]
fn a_wait_that_is_over_is_not_announced() {
    let p = paths("nc5");
    let _c = Cleanup(p.clone());
    let got = with_command(&p, "events = [\"blocked\"]\ndelay_secs = 2");
    let b = env!("CARGO_BIN_EXE_berth");
    let ask = "{\"hook_event_name\":\"Notification\",\"notification_type\":\"agent_needs_input\",\"message\":\"m\"}";
    let hook = |event: &str, payload: &str| {
        format!("printf '%s' '{payload}' | '{b}' hook {event} --agent claude; ")
    };
    let wait = hook("UserPromptSubmit", "{}") + &hook("Notification", ask);
    let over = pane(&p, &format!("{wait}{}sleep 30", hook("Stop", "{}")));
    let still = pane(&p, &format!("{wait}sleep 30"));
    let l = wait_lines(&got, 1);
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(lines(&got).len(), 1, "{:?}", lines(&got));
    assert_eq!(
        (&l[0]["event"], &l[0]["pane"]),
        (&"blocked".into(), &still.into())
    );
    assert!(
        ok(berth(&p, &["inbox", "--json"])).contains(&over),
        "it did block"
    );
}
