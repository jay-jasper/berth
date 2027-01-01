//! `berth inbox`：列出收件箱（S2b 计划 1）。

use berth_client::paths::Paths;
use berth_i18n::tr;
use term_proto::msg::{AttentionItem, AttentionKind, AttentionOrigin};

use crate::commands::{Fail, connect};

fn kind_name(i: &AttentionItem) -> &'static str {
    match AttentionKind::try_from(i.kind).unwrap_or(AttentionKind::Unspecified) {
        AttentionKind::FeedRequest => "feed",
        AttentionKind::Blocked => "blocked",
        AttentionKind::TurnDone => "done",
        AttentionKind::Error => "error",
        AttentionKind::Notification | AttentionKind::Unspecified => "notification",
    }
}

fn origin_name(i: &AttentionItem) -> &'static str {
    match AttentionOrigin::try_from(i.origin).unwrap_or(AttentionOrigin::Unspecified) {
        AttentionOrigin::Hook => "hook",
        AttentionOrigin::TerminalOutput => "terminal",
        AttentionOrigin::Cli | AttentionOrigin::Unspecified => "cli",
    }
}

pub fn item_json(i: &AttentionItem) -> serde_json::Value {
    serde_json::json!({
        "id": i.id, "pane": i.pane, "kind": kind_name(i), "title": i.title, "body": i.body,
        "origin": origin_name(i), "created_unix_ms": i.created_unix_ms, "read": i.read,
    })
}

/// 新到旧，按 `unread` 过滤。
fn selected(items: &[AttentionItem], unread: bool) -> Vec<&AttentionItem> {
    let mut v: Vec<&AttentionItem> = items.iter().filter(|i| !unread || !i.read).collect();
    v.sort_by_key(|i| std::cmp::Reverse(i.id));
    v
}

fn kind_text(i: &AttentionItem) -> &'static str {
    match AttentionKind::try_from(i.kind).unwrap_or(AttentionKind::Unspecified) {
        AttentionKind::FeedRequest | AttentionKind::Blocked => tr!("等待"),
        AttentionKind::TurnDone => tr!("完成"),
        AttentionKind::Error => tr!("出错"),
        AttentionKind::Notification | AttentionKind::Unspecified => tr!("通知"),
    }
}

/// 标题：来自终端输出的加「终端输出：」（规格 5.7）。
pub fn display_title(i: &AttentionItem) -> String {
    if i.origin == AttentionOrigin::TerminalOutput as i32 {
        tr!("终端输出：{title}", title = i.title)
    } else {
        i.title.clone()
    }
}

/// 人读的一行：`• 12  p1aaaa  完成  claude-code：完成：正文`。
pub fn item_line(i: &AttentionItem) -> String {
    let pane: String = if i.pane.is_empty() {
        "-".into()
    } else {
        i.pane.chars().take(6).collect()
    };
    let mut text = display_title(i);
    if !i.body.is_empty() {
        if !text.is_empty() {
            text.push('：');
        }
        text.push_str(&i.body);
    }
    format!(
        "{} {}  {pane}  {}  {text}",
        if i.read { ' ' } else { '•' },
        i.id,
        kind_text(i)
    )
}

pub fn list(paths: &Paths, unread: bool, json: bool, follow: bool) -> Result<(), Fail> {
    let mut c = connect(paths)?;
    if follow {
        // 一直连着的 CLI 算「有客户端在线」（Feed 不会立即交还）。
        drop(c);
        c = berth_client::client::Client::connect(paths, term_proto::msg::ClientKind::Follow)
            .map_err(|e| Fail::new(e.to_string()))?;
    }
    let items = selected(&c.snapshot().attention, unread);
    let mut printed: u64 = c
        .snapshot()
        .attention
        .iter()
        .map(|i| i.id)
        .max()
        .unwrap_or(0);
    if json {
        let list: Vec<serde_json::Value> = items.iter().map(|i| item_json(i)).collect();
        crate::json::emit(serde_json::json!({ "items": list }));
    } else {
        for i in &items {
            println!("{}", item_line(i));
        }
    }
    if !follow {
        return Ok(());
    }
    // 跟随：每出现一个新 id 打印一行，直到连接断开。
    loop {
        let epoch = c.snapshot().epoch;
        match c.wait(std::time::Duration::from_secs(3600), |s| s.epoch != epoch) {
            Ok(()) => {}
            Err(berth_client::client::ClientError::Timeout) => continue,
            Err(_) => return Ok(()),
        }
        let mut fresh: Vec<&AttentionItem> = c
            .snapshot()
            .attention
            .iter()
            .filter(|i| i.id > printed && (!unread || !i.read))
            .collect();
        fresh.sort_by_key(|i| i.id);
        for i in fresh {
            printed = printed.max(i.id);
            if json {
                crate::json::emit(item_json(i));
            } else {
                println!("{}", item_line(i));
            }
        }
    }
}
