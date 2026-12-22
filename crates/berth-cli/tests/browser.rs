//! `berth browser`（P4 L）：无界面的 Chrome 上打开本地网页、快照、点击、填写、按键、控制台、截图；
//! eval 与密码框要用户批准（Feed 请求，测试在 pane 外面回答）。没装 Chromium 系浏览器的机器跳过。
#![cfg(unix)]

mod common;

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use common::*;
use serde_json::Value;

/// 和 daemon 找浏览器的顺序一样的几处常见位置；都没有就跳过。
fn chrome() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("BERTH_BROWSER") {
        return Some(PathBuf::from(p));
    }
    let mac = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    ];
    let linux = [
        "/usr/bin/google-chrome",
        "/usr/bin/google-chrome-stable",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
        "/usr/bin/microsoft-edge",
    ];
    mac.iter()
        .chain(linux.iter())
        .map(PathBuf::from)
        .find(|p| p.is_file())
}

fn json(o: std::process::Output) -> Value {
    serde_json::from_str(&ok(o)).unwrap()
}

/// 跑一个要批准的操作：等 Feed 请求出来，按 `decision` 回答，返回那个命令的结果。
fn approve(p: &berth_client::paths::Paths, args: &[&str], decision: &str) -> std::process::Output {
    let child = Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(args)
        .envs(envs(p))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let id = loop {
        let v = json(berth(p, &["feed", "ls", "--json"]));
        if let Some(id) = v["requests"][0]["id"].as_u64() {
            break id;
        }
        assert!(Instant::now() < deadline, "no approval request");
        std::thread::sleep(Duration::from_millis(100));
    };
    ok(berth(p, &["feed", "answer", &id.to_string(), decision]));
    child.wait_with_output().unwrap()
}

/// 快照里某个角色、名字的那一行的 ref。
fn ref_of(snapshot: &str, role: &str, name: &str) -> String {
    let line = snapshot
        .lines()
        .find(|l| l.contains(&format!("- {role} \"{name}\"")))
        .unwrap_or_else(|| panic!("no {role} {name} in:\n{snapshot}"));
    let at = line.find("[ref=").unwrap() + 5;
    line[at..line[at..].find(']').unwrap() + at].to_string()
}

#[test]
fn an_agent_drives_a_page() {
    let Some(exe) = chrome() else {
        eprintln!("no Chromium-based browser: skipped");
        return;
    };
    let exe = exe.display().to_string();
    let d = start_daemon_with(
        "brw1",
        &[("BERTH_BROWSER_HEADLESS", "1"), ("BERTH_BROWSER", &exe)],
    );
    let p = d.paths.clone();
    let dir = std::env::temp_dir().join(format!("bbrw{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let page = dir.join("page.html");
    std::fs::write(
        &page,
        r#"<!doctype html><title>Demo</title>
<button onclick="document.getElementById('out').textContent='clicked'; console.log('hi from page')">Go</button>
<input aria-label="Name"> <input type="password" aria-label="Secret">
<p id="out">idle</p>"#,
    )
    .unwrap();
    let pane = ok(berth(
        &p,
        &["pane", "new", "--", "/bin/sh", "-c", "sleep 600"],
    ))
    .trim()
    .to_string();
    let br = |args: &[&str]| -> std::process::Output {
        let mut all = vec!["browser", "--pane", pane.as_str()];
        all.extend_from_slice(args);
        berth(&p, &all)
    };

    let opened = json(br(&[
        "open",
        page.to_str().unwrap(),
        "--json",
        "--snapshot",
    ]));
    assert_eq!(opened["title"], "Demo", "{opened}");
    assert!(opened["url"].as_str().unwrap().starts_with("file://"));
    // 侧栏里那一行（有它才有「拾取」）。
    let c = berth_client::client::Client::connect(&p, term_proto::msg::ClientKind::Cli).unwrap();
    let shown = c
        .snapshot()
        .panes
        .iter()
        .find(|x| x.id == pane)
        .map(|x| x.browser.clone());
    assert_eq!(shown.as_deref(), opened["url"].as_str());
    drop(c);
    let snap = opened["snapshot"].as_str().unwrap().to_string();
    let go = ref_of(&snap, "button", "Go");
    let name = ref_of(&snap, "textbox", "Name");
    let secret = ref_of(&snap, "textbox", "Secret");

    let after = ok(br(&["click", &go, "--snapshot"]));
    assert!(after.contains("text: clicked"), "{after}");
    assert!(ok(br(&["console"])).contains("[log] hi from page"));
    // 取过的不再给。
    assert_eq!(ok(br(&["console"])).trim(), "");

    ok(br(&["fill", &name, "ann"]));
    ok(br(&["press", "!"]));
    let snap = ok(br(&["snapshot"]));
    assert!(snap.contains("textbox \"Name\": ann!"), "{snap}");
    assert!(!br(&["press", "NoSuchKey"]).status.success());
    assert!(!br(&["click", "e999999"]).status.success());
    assert!(!br(&["open", "javascript:alert(1)"]).status.success());

    let shot = dir.join("shot.png");
    ok(br(&["screenshot", "--out", shot.to_str().unwrap()]));
    let png = std::fs::read(&shot).unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");

    // eval 要批准：批准了给结果，拒绝了报错。密码框也一样。
    let pane_arg = ["browser", "--pane", pane.as_str()];
    let mut eval = pane_arg.to_vec();
    eval.extend(["eval", "6 * 7"]);
    let o = approve(&p, &eval, "allow");
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "42", "{o:?}");
    let o = approve(&p, &eval, "deny");
    assert!(!o.status.success());
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("没有批准"),
        "{o:?}"
    );
    let mut fill = pane_arg.to_vec();
    fill.extend(["fill", secret.as_str(), "hunter2"]);
    let o = approve(&p, &fill, "deny");
    assert!(!o.status.success(), "{o:?}");

    // 点进密码框再一个字一个字地按：也要批准（审查 I1）。
    ok(br(&["click", &secret]));
    let mut press = pane_arg.to_vec();
    press.extend(["press", "x"]);
    let o = approve(&p, &press, "deny");
    assert!(!o.status.success(), "{o:?}");
    // 普通的键照样能按。
    ok(br(&["press", "Tab"]));
    drop(d);
    let _ = std::fs::remove_dir_all(&dir);
}
