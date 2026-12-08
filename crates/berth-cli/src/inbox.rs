//! `berth inbox`：列出收件箱（S2b 计划 1）。

use berth_client::paths::Paths;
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

pub fn list(paths: &Paths, unread: bool, json: bool, follow: bool) -> Result<(), Fail> {
    let c = connect(paths)?;
    let items = selected(&c.snapshot().attention, unread);
    if json {
        let list: Vec<serde_json::Value> = items.iter().map(|i| item_json(i)).collect();
        println!("{}", serde_json::json!({ "items": list }));
    }
    let _ = follow;
    Ok(())
}
