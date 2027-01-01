//! AI 页的请求经 daemon：状态是 daemon 那台机器的（它的 PATH、它的钥匙串），存 key 的回复不带 key。
#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt;

use berthd::client::Client;
use common::*;
use term_proto::msg::{AiRequest, ClientKind};

#[test]
fn status_comes_from_the_daemons_machine_and_keys_are_not_echoed() {
    let bin = std::env::temp_dir().join(format!("baid{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&bin);
    std::fs::create_dir_all(&bin).unwrap();
    let codex = bin.join("codex");
    std::fs::write(&codex, "#!/bin/sh\necho codex-cli 9.9.9\n").unwrap();
    std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).unwrap();
    let keys = bin.join("keys");
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let d = start_daemon_with(
        "aid",
        &[
            ("PATH", path.as_str()),
            ("BERTH_AI_MEMORY_STORE", keys.to_str().unwrap()),
            ("BERTH_CLI_EXE", env!("CARGO_BIN_EXE_berth")),
        ],
    );
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let req = |op: &str, provider: &str, secret: &str| AiRequest {
        op: op.into(),
        provider: provider.into(),
        secret: secret.into(),
        base_url: String::new(),
    };
    let set = berth_client::ai::request(&mut c, req("key-set", "openai", "sk-daemon-secret-5678"))
        .unwrap();
    assert!(!set.to_string().contains("secret"), "{set}");
    assert_eq!(set["last4"], "5678");
    let st = berth_client::ai::request(&mut c, req("status", "", "")).unwrap();
    let find = |id: &str| {
        st["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(find("codex")["version"], "9.9.9");
    assert_eq!(find("openai")["source"], "keychain");
    assert!(!st.to_string().contains("sk-daemon"));
    assert!(berth_client::ai::request(&mut c, req("rm", "openai", "")).is_err());
    drop(d);
    let _ = std::fs::remove_dir_all(&bin);
}

/// 很长的输出（OpenRouter 那样几百个模型）：daemon 要边跑边读，不能等它退出才读（管道满了它就卡住）。
#[test]
fn a_long_answer_does_not_stall_the_daemon() {
    let bin = std::env::temp_dir().join(format!("baidbig{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&bin);
    std::fs::create_dir_all(&bin).unwrap();
    let fake = bin.join("berth");
    let pad = "x".repeat(200_000);
    std::fs::write(
        &fake,
        format!("#!/bin/sh\nprintf '{{\"models\":[\"{pad}\"]}}\\n'\n"),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let d = start_daemon_with("aidbig", &[("BERTH_CLI_EXE", fake.to_str().unwrap())]);
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let started = std::time::Instant::now();
    let v = berth_client::ai::request(
        &mut c,
        AiRequest {
            op: "models".into(),
            provider: "openrouter".into(),
            secret: String::new(),
            base_url: String::new(),
        },
    )
    .unwrap();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(v["models"][0].as_str().unwrap().len(), 200_000);
    drop(d);
    let _ = std::fs::remove_dir_all(&bin);
}
