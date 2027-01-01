//! `berth events`：状态变化的事件流（NDJSON，每行带 `seq`）。在客户端比较前后两份快照得出，
//! 不改协议。连接断了输出 `{"type":"events_lost"}` 并退出：调用方用 `berth ls --json` 对账后重新订阅。

use serde_json::{Value, json};
use term_proto::msg::{AgentState, Snapshot};

use crate::commands::{Fail, exit};

/// 两份快照之间发生了什么（按类型：pane.added / pane.removed / pane.state / attention.added /
/// feed.added / feed.answered / worktree.added / worktree.removed），每条带 `seq` = 新快照的 epoch。
pub fn diff_events(before: &Snapshot, after: &Snapshot) -> Vec<Value> {
    let seq = after.epoch;
    let mut out = Vec::new();
    let mut push = |kind: &str, mut v: Value| {
        v["type"] = json!(kind);
        v["seq"] = json!(seq);
        out.push(v);
    };
    for p in &after.panes {
        match before.panes.iter().find(|b| b.id == p.id) {
            None => push("pane.added", json!({ "pane": p.id, "title": p.title })),
            Some(b) => {
                let (old, new) = (
                    b.status.clone().unwrap_or_default(),
                    p.status.clone().unwrap_or_default(),
                );
                if (old.state, old.turn) != (new.state, new.turn) {
                    push(
                        "pane.state",
                        json!({ "pane": p.id, "state": state_name(new.state), "turn": new.turn }),
                    );
                }
                if b.alive && !p.alive {
                    push(
                        "pane.exited",
                        json!({ "pane": p.id, "exit_code": p.exit_code }),
                    );
                }
            }
        }
    }
    for b in &before.panes {
        if !after.panes.iter().any(|p| p.id == b.id) {
            push("pane.removed", json!({ "pane": b.id }));
        }
    }
    for a in &after.attention {
        if !before.attention.iter().any(|b| b.id == a.id) {
            push(
                "attention.added",
                json!({ "id": a.id, "pane": a.pane, "title": a.title, "body": a.body }),
            );
        }
    }
    for f in &after.feed {
        if !before.feed.iter().any(|b| b.id == f.id) {
            push(
                "feed.added",
                json!({ "id": f.id, "pane": f.pane, "agent": f.agent, "tool": f.tool }),
            );
        }
    }
    for b in &before.feed {
        if !after.feed.iter().any(|f| f.id == b.id) {
            push("feed.answered", json!({ "id": b.id, "pane": b.pane }));
        }
    }
    for w in &after.worktrees {
        if !before.worktrees.iter().any(|b| b.id == w.id) {
            push("worktree.added", json!({ "id": w.id, "path": w.path }));
        }
    }
    for b in &before.worktrees {
        if !after.worktrees.iter().any(|w| w.id == b.id) {
            push("worktree.removed", json!({ "id": b.id }));
        }
    }
    out
}

fn state_name(state: i32) -> &'static str {
    match AgentState::try_from(state).unwrap_or(AgentState::None) {
        AgentState::None => "none",
        AgentState::Idle => "idle",
        AgentState::Working => "working",
        AgentState::Done => "done",
        AgentState::Blocked => "blocked",
        AgentState::Error => "error",
    }
}

/// 类型过滤：`pane.state` 精确匹配，`pane.*` 匹配一类；空 = 全要。
fn wanted(filter: &[String], kind: &str) -> bool {
    filter.is_empty()
        || filter.iter().any(|f| match f.strip_suffix(".*") {
            Some(prefix) => kind.split('.').next() == Some(prefix),
            None => f == kind,
        })
}

/// 一直跟着打印，直到连接断开（输出 `events_lost`，退出码 5）。
pub fn run(paths: &berth_client::paths::Paths, filter: &[String]) -> Result<(), Fail> {
    // 用普通命令行的身份：Follow 会让 daemon 当作有人在线，把权限请求挂成没人看得见的 Feed 卡片。
    let mut c = berth_client::client::Client::connect(paths, term_proto::msg::ClientKind::Cli)
        .map_err(|e| Fail::unreachable(e.to_string()))?;
    let mut before = c.snapshot().clone();
    loop {
        let epoch = c.snapshot().epoch;
        match c.wait(std::time::Duration::from_secs(3600), |s| s.epoch != epoch) {
            Ok(()) => {}
            Err(berth_client::client::ClientError::Timeout) => continue,
            Err(_) => {
                crate::json::emit(json!({ "type": "events_lost", "seq": before.epoch }));
                return Err(Fail {
                    code: exit::UNREACHABLE,
                    msg: String::new(),
                });
            }
        }
        let after = c.snapshot().clone();
        // 管道那头关了（`berth events | head -1`）：安静地退出。
        let mut out = std::io::stdout().lock();
        for e in diff_events(&before, &after) {
            if wanted(filter, e["type"].as_str().unwrap_or_default())
                && std::io::Write::write_all(
                    &mut out,
                    format!("{}\n", crate::json::wrap(e)).as_bytes(),
                )
                .and_then(|()| std::io::Write::flush(&mut out))
                .is_err()
            {
                return Ok(());
            }
        }
        drop(out);
        before = after;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use term_proto::msg::{AttentionItem, PaneState, PaneStatus};

    fn pane(id: &str, state: AgentState, turn: u64) -> PaneState {
        PaneState {
            id: id.into(),
            alive: true,
            status: Some(PaneStatus {
                state: state as i32,
                turn,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn changes_become_events() {
        let before = Snapshot {
            epoch: 1,
            panes: vec![
                pane("p1", AgentState::Working, 1),
                pane("p2", AgentState::Idle, 0),
            ],
            ..Default::default()
        };
        let after = Snapshot {
            epoch: 2,
            panes: vec![
                pane("p1", AgentState::Done, 1),
                pane("p3", AgentState::None, 0),
            ],
            attention: vec![AttentionItem {
                id: 7,
                pane: "p1".into(),
                title: "done".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let ev = diff_events(&before, &after);
        let kinds: Vec<&str> = ev.iter().map(|e| e["type"].as_str().unwrap()).collect();
        assert_eq!(
            kinds,
            [
                "pane.state",
                "pane.added",
                "pane.removed",
                "attention.added"
            ]
        );
        assert!(ev.iter().all(|e| e["seq"] == 2));
        assert_eq!(ev[0]["state"], "done");
        assert!(diff_events(&after, &after).is_empty());
    }

    #[test]
    fn filter_matches_exact_and_family() {
        let f = vec!["pane.*".to_string(), "attention.added".to_string()];
        assert!(wanted(&f, "pane.state") && wanted(&f, "attention.added"));
        assert!(!wanted(&f, "feed.added"));
        assert!(wanted(&[], "anything"));
    }
}
