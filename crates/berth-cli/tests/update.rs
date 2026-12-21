//! `berth update`（规格 C）：用 PATH 里的假 `curl`，不联网。
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::process::Command;

fn update(name: &str, script: &str) -> (bool, String) {
    let dir = std::env::temp_dir().join(format!("bup{}{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let curl = dir.join("curl");
    std::fs::write(&curl, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut berth = Command::new(env!("CARGO_BIN_EXE_berth"));
    let o = berth.arg("update").env("PATH", &dir).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let text = [o.stdout, o.stderr].concat();
    (o.status.success(), String::from_utf8(text).unwrap())
}

#[test]
fn it_says_whether_there_is_a_newer_version() {
    let (ok, text) = update("n", r#"printf '{"tag_name":"v999.1.0"}\n200'"#);
    assert!(
        ok && text.contains("999.1.0") && text.contains("https://github.com/"),
        "{text}"
    );
    let (ok, text) = update("s", r#"printf '{"tag_name":"v0.0.1"}\n200'"#);
    assert!(ok && text.contains("没有比"), "{text}");
    // 还没有发布过。
    let (ok, text) = update("0", r"printf '{}\n404'");
    assert!(ok && text.contains("没有比"), "{text}");
    let (ok, text) = update("f", "echo 'could not resolve host' >&2; exit 6");
    assert!(!ok && text.contains("could not resolve host"), "{text}");
}

/// 只问 GitHub 那一个地址，不带别的东西。
#[test]
fn the_request_carries_nothing_personal() {
    let (_, text) = update("a", r#"echo "$*" >&2; exit 1"#);
    let want = "-sSL --proto =https --max-time 15 --max-filesize 4000000 -w";
    let url = "https://api.github.com/repos/jay-jasper/berth/releases/latest";
    let words: Vec<&str> = text.split_whitespace().collect();
    // `berth: 连不上 GitHub：` 之后就是 curl 收到的全部参数（`-w` 的值里有个换行）。
    let got = words.join(" ");
    assert!(
        got.ends_with(&format!("{want} %{{http_code}} {url}")),
        "{got}"
    );
    assert!(got.contains(&format!("：{want}")), "{got}");
}
