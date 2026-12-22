//! `berth open <url>…`（S6d）：pane 里的程序要开浏览器（`BROWSER`）时，交给 Berth 的窗口按链接的规矩打开。
//! 没有窗口连着（或 daemon 没在跑）时用系统的打开方式，只开 `http(s)`。

use berth_i18n::tr;
use std::time::Duration;

use berth_client::client::Client;
use berth_client::paths::Paths;
use term_proto::msg::{ClientKind, OpenRequest, request, response};

use crate::commands::Fail;

pub fn run(urls: Vec<String>, paths: &Paths) -> Result<(), Fail> {
    if urls.is_empty() {
        return Err(Fail::usage(tr!("要给一个地址")));
    }
    let pane = std::env::var("BERTH_PANE_ID").unwrap_or_default();
    // 不为了开一个链接去起 daemon。
    let mut client = Client::connect(paths, ClientKind::Cli).ok();
    for url in urls {
        let Some(c) = client.as_mut() else {
            open_here(&url)?;
            continue;
        };
        let req = request::Req::Open(OpenRequest {
            pane: pane.clone(),
            url: url.clone(),
        });
        // 只在 daemon 明说「没有窗口」时自己开：没收到回答时可能已经开了，不再开第二次。
        match c.request(req, Duration::from_secs(5)) {
            Ok(response::Resp::Open(r)) if r.delivered => {}
            Ok(response::Resp::Open(_)) => open_here(&url)?,
            Ok(_) => return Err(Fail::new(tr!("意外的响应"))),
            Err(e) => return Err(Fail::new(tr!("没有交给 Berth：{e}", e = e))),
        }
    }
    Ok(())
}

/// 没有窗口：只开看得懂的 `http(s)` 地址，交给系统。
fn open_here(url: &str) -> Result<(), Fail> {
    if !plain_web(url) {
        return Err(Fail::new(tr!(
            "没有 Berth 窗口，只直接打开 http(s) 地址：{url}",
            url = url
        )));
    }
    let mut cmd = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        // 不经 cmd 的 `start`（地址里的 `&` 会被当成命令分隔符），也不用 explorer（它把逗号当成参数分隔）。
        let mut c = std::process::Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else {
        std::process::Command::new("xdg-open")
    };
    // BROWSER 指着我们自己：xdg-open 在没有桌面环境时会用它，就又回到这里，一直调下去。
    cmd.env_remove("BROWSER")
        .arg(url)
        .status()
        .map_err(|e| Fail::new(tr!("打不开 {url}：{e}", url = url, e = e)))?;
    Ok(())
}

/// `http(s)://主机…`，没有空白、控制字符、反斜杠、引号，主机部分不带用户名。
fn plain_web(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let Some(rest) = lower
        .strip_prefix("http://")
        .or_else(|| lower.strip_prefix("https://"))
    else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    url.len() <= 8192
        && !host.is_empty()
        && !host.contains('@')
        && !url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\\' | '"' | '\'' | '`'))
}

#[cfg(test)]
mod tests {
    use super::plain_web;

    #[test]
    fn only_plain_web_addresses_open_without_a_window() {
        assert!(plain_web("http://localhost:5173/"));
        assert!(plain_web("HTTPS://example.com/a?b=1&c=2#x"));
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "http://",
            "http://user@evil.example/",
            "http://a b/",
            "http://a\\b/",
            "ssh://host",
            "http://x/\"",
        ] {
            assert!(!plain_web(bad), "{bad}");
        }
    }
}
