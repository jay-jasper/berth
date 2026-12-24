//! 局域网网页远程控制（ADE F6）：用系统的 curl（-k，自签证书）打本机的 daemon。
//! 没配对 401；配对码一次有效；配对后能看状态与输出；改东西不带 X-Berth 头 403；吊销后 401。
#![cfg(unix)]

mod common;

use std::process::Command;
use std::time::{Duration, Instant};

use common::*;
use serde_json::Value;

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// curl：(状态码, 正文)。`cookies`：cookie 罐文件。
fn curl(url: &str, cookies: &std::path::Path, extra: &[&str]) -> (u16, String) {
    let out = Command::new("curl")
        .args(["-sk", "-o", "-", "-w", "\n%{http_code}", "-b"])
        .arg(cookies)
        .arg("-c")
        .arg(cookies)
        .args(extra)
        .arg(url)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let (body, code) = text.rsplit_once('\n').unwrap_or(("", "0"));
    (code.trim().parse().unwrap_or(0), body.to_string())
}

#[test]
fn a_paired_device_sees_state_and_a_revoked_one_does_not() {
    if Command::new("curl").arg("--version").output().is_err() {
        return;
    }
    let port = free_port();
    let p = paths("rc");
    std::fs::create_dir_all(&p.data_dir).unwrap();
    std::fs::write(
        p.data_dir.join("config.toml"),
        format!("[remote_control]\nlisten = \"127.0.0.1:{port}\"\n"),
    )
    .unwrap();
    // 测试只能从本机连：放开「本机不能配对」这一条（只有起 daemon 的人能设）。
    let d = start_daemon_at(
        p,
        &[
            ("BERTH_APPROVE_WITHOUT_TTY", "1"),
            ("BERTH_WEBCTL_ALLOW_LOCAL", "1"),
        ],
    );
    let p = d.paths.clone();
    let base = format!("https://127.0.0.1:{port}");
    let jar = p.data_dir.join("jar");
    // 服务起来要一会儿。
    let deadline = Instant::now() + Duration::from_secs(20);
    while curl(&format!("{base}/"), &jar, &[]).0 != 200 {
        assert!(Instant::now() < deadline, "server never came up");
        std::thread::sleep(Duration::from_millis(200));
    }
    let status = ok(berth(&p, &["remote-control", "status"]));
    assert!(
        status.contains(&port.to_string()) && status.contains(':'),
        "{status}"
    );
    let pane = ok(berth(
        &p,
        &[
            "pane",
            "new",
            "--",
            "sh",
            "-c",
            "echo hello-remote; sleep 60",
        ],
    ))
    .trim()
    .to_string();
    // 没配对：看不到。
    assert_eq!(curl(&format!("{base}/api/state"), &jar, &[]).0, 401);
    // 配对：码一次有效；不带 X-Berth 头不收。
    let code = ok(berth(&p, &["remote-control", "pair"]))
        .trim()
        .to_string();
    let body = format!(r#"{{"code":"{code}","name":"phone"}}"#);
    let post = |extra: &[&str]| {
        let mut args = vec![
            "-X",
            "POST",
            "-H",
            "content-type: application/json",
            "--data",
            body.as_str(),
        ];
        args.extend_from_slice(extra);
        curl(&format!("{base}/pair"), &jar, &args).0
    };
    assert_eq!(post(&[]), 403, "missing X-Berth");
    assert_eq!(post(&["-H", "X-Berth: 1"]), 200);
    assert_eq!(post(&["-H", "X-Berth: 1"]), 403, "code used");
    // 配对后能看状态与输出。
    let (code_state, state) = curl(&format!("{base}/api/state"), &jar, &[]);
    assert_eq!(code_state, 200, "{state}");
    let v: Value = serde_json::from_str(&state).unwrap();
    assert!(
        v["panes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["id"] == pane.as_str()),
        "{state}"
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (_, tail) = curl(&format!("{base}/api/pane/{pane}/tail"), &jar, &[]);
        if tail.contains("hello-remote") {
            break;
        }
        assert!(Instant::now() < deadline, "{tail}");
        std::thread::sleep(Duration::from_millis(200));
    }
    // 吊销：再也看不到。
    let devices = ok(berth(&p, &["remote-control", "devices"]));
    let id = devices
        .lines()
        .find(|l| l.contains("phone"))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_string();
    ok(berth(&p, &["remote-control", "revoke", &id]));
    assert_eq!(curl(&format!("{base}/api/state"), &jar, &[]).0, 401);
}

/// 从这台机器自己配对（比如 pane 里的 agent 看到了配对码）：不收；网页也不能「总是允许」。
#[test]
fn pairing_from_this_machine_is_refused() {
    if Command::new("curl").arg("--version").output().is_err() {
        return;
    }
    let port = free_port();
    let p = paths("rclocal");
    std::fs::create_dir_all(&p.data_dir).unwrap();
    std::fs::write(
        p.data_dir.join("config.toml"),
        format!("[remote_control]\nlisten = \"127.0.0.1:{port}\"\n"),
    )
    .unwrap();
    let d = start_daemon_at(p, &[("BERTH_APPROVE_WITHOUT_TTY", "1")]);
    let p = d.paths.clone();
    let base = format!("https://127.0.0.1:{port}");
    let jar = p.data_dir.join("jar");
    let deadline = Instant::now() + Duration::from_secs(20);
    while curl(&format!("{base}/"), &jar, &[]).0 != 200 {
        assert!(Instant::now() < deadline, "server never came up");
        std::thread::sleep(Duration::from_millis(200));
    }
    let out = berth(&p, &["remote-control", "pair"]);
    // 扫码配对：stderr 里有二维码。
    assert!(String::from_utf8_lossy(&out.stderr).contains('█'));
    let code = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let body = format!(r#"{{"code":"{code}","name":"x"}}"#);
    let (status, _) = curl(
        &format!("{base}/pair"),
        &jar,
        &[
            "-X",
            "POST",
            "-H",
            "X-Berth: 1",
            "-H",
            "content-type: application/json",
            "--data",
            &body,
        ],
    );
    assert_eq!(status, 403);
}
