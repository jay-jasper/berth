//! 内置的 Claude API agent（`berth chat new --api`）：daemon 用它旁边的 `berth acp-claude` 起；
//! 没有凭证时 Chat 里说清楚怎么登录。API 地址指到本机一个没人听的端口：测试绝不会真的发请求。

mod common;

use std::time::{Duration, Instant};

use common::*;

#[test]
fn the_api_chat_starts_and_explains_missing_credentials() {
    let empty = std::env::temp_dir().join(format!("bapi{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&empty);
    std::fs::create_dir_all(&empty).unwrap();
    let empty = empty.canonicalize().unwrap();
    let cfg = empty.to_str().unwrap();
    let d = start_daemon_with(
        "api1",
        &[
            ("BERTH_CLI_EXE", env!("CARGO_BIN_EXE_berth")),
            // 空的等于没设；空的配置目录里没有 `ant auth login` 的登录。
            ("ANTHROPIC_API_KEY", ""),
            ("ANTHROPIC_AUTH_TOKEN", ""),
            ("ANTHROPIC_PROFILE", ""),
            ("ANTHROPIC_CONFIG_DIR", cfg),
            ("ANTHROPIC_BASE_URL", "http://127.0.0.1:9"),
        ],
    );
    let p = d.paths.clone();
    let pane = ok(berth(&p, &["chat", "new", "--api", "--cwd", cfg]))
        .trim()
        .to_string();
    let ls = ok(berth(&p, &["ls", "--json"]));
    assert!(ls.contains("Claude (API)"), "{ls}");
    ok(berth(
        &p,
        &["chat", "send", &pane, "--text", "hi", "--wait"],
    ));
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let cards = ok(berth(&p, &["chat", "read", &pane, "--json"]));
        if cards.contains("ant auth login") && cards.contains("ANTHROPIC_API_KEY") {
            break;
        }
        assert!(Instant::now() < deadline, "no sign-in hint in:\n{cards}");
        std::thread::sleep(Duration::from_millis(200));
    }
    drop(d);
    let _ = std::fs::remove_dir_all(&empty);
}
